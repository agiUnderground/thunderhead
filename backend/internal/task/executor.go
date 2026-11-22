package task

import (
	"context"
	"encoding/json"
	"fmt"
	"image"
	"image/draw"
	"log"
	"strings"
	"time"

	"internal/vision"
	actionpkg "useless-agent/internal/action"
	"useless-agent/internal/config"
	imagepkg "useless-agent/internal/image"
	"useless-agent/internal/llm"
	"useless-agent/internal/mouse"
	"useless-agent/internal/ocr"
	"useless-agent/internal/screenshot"
	"useless-agent/internal/storage"
	"useless-agent/internal/token"
	"useless-agent/pkg/x11"
)

const (
	maxTotalIterations   int64 = 40
	maxSubtaskIterations int64 = 12
	maxReplanAttempts          = 3
)

// ScreenObservation holds a complete snapshot of the desktop state for one step.
type ScreenObservation struct {
	Screenshot         image.Image
	Grayscale          *image.Gray
	ColorsDistribution string
	X11WindowsJSON     string
	DetectedWindows    string
	OCRResultsJSON     string
	TextChangesJSON    string
	TextChangesSummary string
	BoundingBoxesJSON  string
	CursorPositionJSON string
	OCRNearCursorJSON  string
}

// ExecutionDeps encapsulates external dependencies of ExecuteTask for clean architecture and testability.
type ExecutionDeps struct {
	PrepareArtifactsDir   func(taskID string) (string, error)
	CaptureObservation    func(ctx context.Context, task *Task, previousOCR string, iteration int64, includeCursorOCR bool) (*ScreenObservation, error)
	GetCursorPositionJSON func() (string, error)
	BreakGoalIntoSubtasks func(ctx context.Context, provider, model, thinkingLevel, goal string) ([]SubTask, error)
	ReplanSubtasks        func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, verifierFeedback, ocrJSON, windowsJSON string) ([]SubTask, error)
	SendMessageToLLM      func(ctx context.Context, provider, model, thinkingLevel, artifactsDir, prompt, bboxes, ocrContext, ocrDelta, prevExecutedCommands string, iteration int64, prevCursorPosJSONString, allWindowsJSONString, x11WindowsData, colorsDistribution string) ([]actionpkg.Action, string, error)
	ExecuteActions        func(ctx context.Context, task *Task, subtaskID int, actions []actionpkg.Action) error
	VerifySubtask         func(ctx context.Context, provider, model, thinkingLevel, subtaskGoal, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string)
	VerifyMainGoal        func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string)
	Sleep                 func(ctx context.Context, d time.Duration) bool
	UpdateTaskStatus      func(taskID, status, message string)
	UpdateSubtask         func(taskID string, subtaskID int, description string, isActive bool, actions []actionpkg.Action)
	BroadcastUpdate       func(updateType string, data interface{})
	CleanupUserAssist     func(taskID string)
	GetUserAssist         func(taskID string) *UserAssistMessage
}

func defaultExecutionDeps() ExecutionDeps {
	return ExecutionDeps{
		PrepareArtifactsDir:   storage.GetTaskArtifactsDir,
		CaptureObservation:    captureScreenObservation,
		GetCursorPositionJSON: getCursorPositionJSON,
		BreakGoalIntoSubtasks: breakGoalIntoSubtasks,
		ReplanSubtasks:        replanSubtasks,
		SendMessageToLLM:      sendMessageToLLM,
		ExecuteActions:        executeSubtaskActions,
		VerifySubtask:         isGoalAchieved,
		VerifyMainGoal:        isMainGoalAchieved,
		Sleep:                 sleepWithContext,
		UpdateTaskStatus:      UpdateTaskStatus,
		UpdateSubtask:         UpdateSubtask,
		BroadcastUpdate:       BroadcastExecutionEngineUpdate,
		CleanupUserAssist:     CleanupUserAssistMessages,
		GetUserAssist:         GetUserAssistMessage,
	}
}

// ExecuteTask executes a task with the refined AGILoop implementation.
func ExecuteTask(task *Task) {
	executeTaskWithDeps(task, defaultExecutionDeps())
}

func executeTaskWithDeps(task *Task, deps ExecutionDeps) {
	log.Printf("=== EXECUTING TASK %s ===", task.ID)
	log.Printf("Task message: %s (provider: %s, model: %s)", task.Message, task.Provider, task.Model)
	defer deps.CleanupUserAssist(task.ID)

	artifactsDir, artErr := deps.PrepareArtifactsDir(task.ID)
	if artErr != nil {
		log.Printf("Warning: failed to prepare artifacts dir for task %s: %v", task.ID, artErr)
	} else {
		log.Printf("Task artifacts directory: %s", artifactsDir)
	}

	if checkCanceled(task, deps, "before planning") {
		return
	}

	goal := task.Message
	prevCursorPositionJSONString, _ := deps.GetCursorPositionJSON()

	subtasks, err := deps.BreakGoalIntoSubtasks(task.Context, task.Provider, task.Model, task.ThinkingLevel, goal)
	if err != nil {
		if task.Context.Err() == context.Canceled {
			checkCanceled(task, deps, "during goal breakdown")
			return
		}
		log.Printf("Failed to break down goal into subtasks: %v. Falling back to single subtask.", err)
		subtasks = []SubTask{{Id: 1, Description: goal}}
	}
	if len(subtasks) == 0 {
		log.Printf("Goal breakdown returned 0 subtasks for task %s; falling back to main goal as single subtask.", task.ID)
		subtasks = []SubTask{{Id: 1, Description: goal}}
	}

	nextSubtaskID := normalizeSubtaskIDs(subtasks, 1)
	for _, st := range subtasks {
		deps.UpdateSubtask(task.ID, st.Id, st.Description, false, []actionpkg.Action{})
	}

	deps.BroadcastUpdate("taskUpdate", map[string]interface{}{
		"taskId":  task.ID,
		"status":  task.Status,
		"message": task.Message,
	})

	var (
		iteration          int64 = 1
		previousOCRText    string
		prevActionsJSON    string
		completedSubtasks  []string
		lastObs            *ScreenObservation
		lastColorsBefore   string
		lastPrevCursorPos  = prevCursorPositionJSONString
		lastExecutedAction string
	)

	for replanAttempt := 0; replanAttempt <= maxReplanAttempts; replanAttempt++ {
		if checkCanceled(task, deps, "at start of AGI loop") {
			return
		}

		for _, subtask := range subtasks {
			if checkCanceled(task, deps, "before subtask") {
				return
			}

			var (
				subtaskCompleted bool
				nextPrompt       string
				promptLog        []PromptLog
			)
			promptLog = append(promptLog, PromptLog{Iteration: 0, Message: subtask.Description})

			for subtaskIter := int64(0); subtaskIter < maxSubtaskIterations && iteration <= maxTotalIterations; subtaskIter++ {
				if checkCanceled(task, deps, "at start of subtask iteration") {
					return
				}

				beforeObs, obsErr := deps.CaptureObservation(task.Context, task, previousOCRText, iteration, false)
				if obsErr != nil {
					if task.Context.Err() == context.Canceled {
						checkCanceled(task, deps, "during pre-action observation")
						return
					}
					log.Printf("Failed to capture pre-action observation for task %s: %v", task.ID, obsErr)
					failTask(task, deps, "Failed to capture screenshot")
					return
				}
				previousOCRText = beforeObs.OCRResultsJSON

				log.Printf("iteration %d (subtask %d, attempt %d/%d), main goal: %s", iteration, subtask.Id, subtaskIter+1, maxSubtaskIterations, goal)
				log.Printf("iteration %d, current subtask: %s", iteration, subtask.Description)

				userAssistMsg := deps.GetUserAssist(task.ID)
				activePrompt := buildSubtaskPrompt(goal, subtask.Description, nextPrompt, userAssistMsg)

				historyContext := buildHistoryContext(prevActionsJSON, promptLog)

				actions, actionsJSONString, llmErr := deps.SendMessageToLLM(
					task.Context,
					task.Provider,
					task.Model,
					task.ThinkingLevel,
					artifactsDir,
					activePrompt,
					beforeObs.BoundingBoxesJSON,
					beforeObs.OCRResultsJSON,
					beforeObs.TextChangesSummary,
					historyContext,
					iteration,
					prevCursorPositionJSONString,
					beforeObs.DetectedWindows,
					beforeObs.X11WindowsJSON,
					beforeObs.ColorsDistribution,
				)

				deps.UpdateSubtask(task.ID, subtask.Id, subtask.Description, true, actions)
				deps.BroadcastUpdate("subtaskUpdate", map[string]interface{}{
					"taskId":      task.ID,
					"subtaskId":   subtask.Id,
					"description": subtask.Description,
					"isActive":    true,
				})

				if llmErr != nil {
					if task.Context.Err() == context.Canceled {
						checkCanceled(task, deps, "during LLM communication")
						return
					}
					log.Printf("Task %s failed due to LLM communication error: %v", task.ID, llmErr)
					failTask(task, deps, "Failed to communicate with LLM")
					return
				}

				if execErr := deps.ExecuteActions(task.Context, task, subtask.Id, actions); execErr != nil {
					if task.Context.Err() == context.Canceled {
						checkCanceled(task, deps, "during action execution")
						return
					}
					log.Printf("Error executing actions for subtask %d: %v", subtask.Id, execErr)
				}

				if checkCanceled(task, deps, "after action execution") {
					return
				}

				afterObs, obsErr := deps.CaptureObservation(task.Context, task, previousOCRText, iteration+1, true)
				if obsErr != nil {
					if task.Context.Err() == context.Canceled {
						checkCanceled(task, deps, "during post-action observation")
						return
					}
					log.Printf("Failed to capture post-action observation for task %s: %v", task.ID, obsErr)
					failTask(task, deps, "Failed to capture screenshot")
					return
				}
				previousOCRText = afterObs.OCRResultsJSON

				lastObs = afterObs
				lastColorsBefore = beforeObs.ColorsDistribution
				lastPrevCursorPos = prevCursorPositionJSONString
				lastExecutedAction = actionsJSONString

				verified, verdictDesc, retryPrompt := deps.VerifySubtask(
					task.Context,
					task.Provider,
					task.Model,
					task.ThinkingLevel,
					subtask.Description,
					afterObs.BoundingBoxesJSON,
					afterObs.OCRResultsJSON,
					afterObs.TextChangesJSON,
					afterObs.TextChangesSummary,
					actionsJSONString,
					iteration,
					prevCursorPositionJSONString,
					afterObs.DetectedWindows,
					afterObs.CursorPositionJSON,
					afterObs.OCRNearCursorJSON,
					beforeObs.ColorsDistribution,
					afterObs.ColorsDistribution,
				)

				if checkCanceled(task, deps, "after subtask verification") {
					return
				}

				log.Printf("Subtask %d verdict (achieved=%v): %s", subtask.Id, verified, verdictDesc)
				iteration++
				prevActionsJSON = actionsJSONString
				prevCursorPositionJSONString = afterObs.CursorPositionJSON

				if verified {
					subtaskCompleted = true
					completedSubtasks = append(completedSubtasks, subtask.Description)
					deps.UpdateSubtask(task.ID, subtask.Id, subtask.Description, false, actions)
					deps.BroadcastUpdate("subtaskUpdate", map[string]interface{}{
						"taskId":      task.ID,
						"subtaskId":   subtask.Id,
						"description": subtask.Description,
						"isActive":    false,
					})
					break
				}

				nextPrompt = retryPrompt
				if nextPrompt != "" {
					promptLog = append(promptLog, PromptLog{Iteration: iteration - 1, Message: nextPrompt})
				}

				if !deps.Sleep(task.Context, 1*time.Second) {
					checkCanceled(task, deps, "during iteration cooldown")
					return
				}
			}

			if !subtaskCompleted {
				log.Printf("Subtask %d (%s) did not complete within iteration budget.", subtask.Id, subtask.Description)
				deps.UpdateSubtask(task.ID, subtask.Id, subtask.Description, false, []actionpkg.Action{})
				if iteration > maxTotalIterations {
					failTask(task, deps, fmt.Sprintf("Task exceeded maximum iteration limit (%d) before achieving main goal", maxTotalIterations))
					return
				}
				// Break out of remaining static subtasks so the main-goal check & replanner can adapt.
				break
			}
		}

		if checkCanceled(task, deps, "before main goal verification") {
			return
		}

		// Ensure we have a current observation before verifying the main goal.
		if lastObs == nil {
			obs, obsErr := deps.CaptureObservation(task.Context, task, previousOCRText, iteration, true)
			if obsErr != nil {
				if task.Context.Err() == context.Canceled {
					checkCanceled(task, deps, "during main goal observation")
					return
				}
				failTask(task, deps, "Failed to capture screenshot for main goal verification")
				return
			}
			lastObs = obs
			lastColorsBefore = obs.ColorsDistribution
		}

		// Explicitly verify whether the ENTIRE main goal is achieved, not just one subtask.
		mainAchieved, mainVerdictDesc, mainNextPrompt := deps.VerifyMainGoal(
			task.Context,
			task.Provider,
			task.Model,
			task.ThinkingLevel,
			goal,
			completedSubtasks,
			lastObs.BoundingBoxesJSON,
			lastObs.OCRResultsJSON,
			lastObs.TextChangesJSON,
			lastObs.TextChangesSummary,
			lastExecutedAction,
			iteration,
			lastPrevCursorPos,
			lastObs.DetectedWindows,
			lastObs.CursorPositionJSON,
			lastObs.OCRNearCursorJSON,
			lastColorsBefore,
			lastObs.ColorsDistribution,
		)

		if checkCanceled(task, deps, "after main goal verification") {
			return
		}

		log.Printf("Main goal verdict (achieved=%v, replanAttempt=%d/%d): %s", mainAchieved, replanAttempt, maxReplanAttempts, mainVerdictDesc)
		if mainAchieved {
			log.Println("GOAL ACHIEVED! breaking AGIloop...")
			deps.UpdateTaskStatus(task.ID, "completed", task.Message)
			deps.BroadcastUpdate("taskUpdate", map[string]interface{}{
				"taskId":  task.ID,
				"status":  "completed",
				"message": task.Message,
			})
			deps.BroadcastUpdate("completionEvent", map[string]interface{}{
				"taskId": task.ID,
				"event":  "completed",
			})
			return
		}

		if iteration > maxTotalIterations || replanAttempt >= maxReplanAttempts {
			reason := fmt.Sprintf("Main goal not achieved after %d replan attempts: %s", replanAttempt, mainVerdictDesc)
			log.Printf("Task %s failed: %s", task.ID, reason)
			failTask(task, deps, reason)
			return
		}

		// Replan remaining subtasks to achieve the main goal.
		feedback := mainVerdictDesc
		if mainNextPrompt != "" {
			feedback = strings.TrimSpace(mainVerdictDesc + "\nSuggested next step: " + mainNextPrompt)
		}

		nextSubtasks, replanErr := deps.ReplanSubtasks(
			task.Context,
			task.Provider,
			task.Model,
			task.ThinkingLevel,
			goal,
			completedSubtasks,
			feedback,
			lastObs.OCRResultsJSON,
			lastObs.DetectedWindows,
		)
		if replanErr != nil {
			if task.Context.Err() == context.Canceled {
				checkCanceled(task, deps, "during replanning")
				return
			}
			log.Printf("Replanning failed: %v", replanErr)
		}
		if len(nextSubtasks) == 0 {
			fallbackDesc := mainNextPrompt
			if strings.TrimSpace(fallbackDesc) == "" {
				fallbackDesc = goal
			}
			nextSubtasks = []SubTask{{Id: nextSubtaskID, Description: fallbackDesc}}
		}

		nextSubtaskID = normalizeSubtaskIDs(nextSubtasks, nextSubtaskID)
		for _, st := range nextSubtasks {
			deps.UpdateSubtask(task.ID, st.Id, st.Description, false, []actionpkg.Action{})
		}
		subtasks = nextSubtasks
	}
}

func checkCanceled(task *Task, deps ExecutionDeps, stage string) bool {
	select {
	case <-task.Context.Done():
		log.Printf("Task %s canceled %s", task.ID, stage)
		deps.UpdateTaskStatus(task.ID, "canceled", "Task canceled by user")
		return true
	default:
		return false
	}
}

func failTask(task *Task, deps ExecutionDeps, reason string) {
	deps.UpdateTaskStatus(task.ID, "broken", reason)
	deps.BroadcastUpdate("completionEvent", map[string]interface{}{
		"taskId": task.ID,
		"event":  "broken",
	})
}

func normalizeSubtaskIDs(subtasks []SubTask, startID int) int {
	nextID := startID
	for i := range subtasks {
		subtasks[i].Id = nextID
		nextID++
	}
	return nextID
}

func buildSubtaskPrompt(mainGoal, subtaskDesc, nextPrompt string, userAssist *UserAssistMessage) string {
	var b strings.Builder
	b.WriteString(subtaskDesc)
	if strings.TrimSpace(mainGoal) != "" && strings.TrimSpace(mainGoal) != strings.TrimSpace(subtaskDesc) {
		b.WriteString("\n\nOVERALL MAIN GOAL: ")
		b.WriteString(mainGoal)
	}
	if strings.TrimSpace(nextPrompt) != "" {
		b.WriteString("\n\nPREVIOUS ATTEMPT FEEDBACK / NEXT STEP: ")
		b.WriteString(nextPrompt)
	}
	if userAssist != nil && strings.TrimSpace(userAssist.Message) != "" {
		b.WriteString("\n\nHELPER MESSAGE FROM THE USER: ")
		b.WriteString(userAssist.Message)
	}
	return b.String()
}

func buildHistoryContext(prevActionsJSON string, promptLog []PromptLog) string {
	if strings.TrimSpace(prevActionsJSON) != "" {
		return prevActionsJSON
	}
	promptLogBytes, err := json.Marshal(promptLog)
	if err != nil {
		return "[]"
	}
	return string(promptLogBytes)
}

func sleepWithContext(ctx context.Context, d time.Duration) bool {
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}

func captureScreenObservation(ctx context.Context, task *Task, previousOCR string, iteration int64, includeCursorOCR bool) (*ScreenObservation, error) {
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}

	screenshotImg, err := screenshot.CaptureX11Screenshot()
	if err != nil {
		return nil, err
	}

	colorsDist := imagepkg.DominantColorsToJSONString(imagepkg.DominantColors(screenshotImg, 10))
	grayscale := screenshot.ConvertToGrayscale(screenshotImg)

	if ctx.Err() != nil {
		return nil, ctx.Err()
	}

	ocrResults := ocr.OCR(grayscale)

	x11WindowsData, x11Err := getX11WindowsData()
	detectedWindowsJSON := x11WindowsData
	if x11Err != nil {
		log.Printf("Failed to get X11 windows data, falling back to visual window detection: %v", x11Err)
		x11WindowsData = "[]"
		var detectedWindows []string
		for _, ocrElement := range ocrResults {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			ocrElementBB := image.Rect(ocrElement.BoundingBox.XMin, ocrElement.BoundingBox.YMin, ocrElement.BoundingBox.XMax, ocrElement.BoundingBox.YMax)
			windowsJSONString, detectErr := vision.DetectWindow(grayscale, ocrElementBB, ocrElement.Text)
			if detectErr != nil {
				continue
			}
			detectedWindows = append(detectedWindows, windowsJSONString)
		}
		detectedWindowsJSON = "[" + strings.Join(detectedWindows, ",") + "]"
	}

	ocrResultsJSON := ocr.OCRtoJSONString(ocrResults)
	if len(ocrResultsJSON) > 10000 {
		ocrDataMerged := ocr.MergeCloseText(ocrResults, 20, 40)
		ocrResultsJSON = ocr.OCRtoJSONString(ocrDataMerged)
	}

	var textChangesJSON, textChangesSummary string
	if previousOCR != "" {
		textChanges, deltaErr := ocr.GetOCRDelta(previousOCR, ocrResultsJSON)
		if deltaErr != nil {
			log.Printf("Failed to get OCR Delta[iteration: %d]: %v", iteration, deltaErr)
		} else {
			textChangesJSON, deltaErr = ocr.GetOCRDeltaJSONString(textChanges)
			if deltaErr != nil {
				log.Printf("Failed to get OCR Delta JSON string[iteration: %d]: %v", iteration, deltaErr)
			} else if ctx.Err() == nil {
				textChangesSummary, deltaErr = getOCRDeltaAbstractDescription(ctx, task.Provider, task.Model, task.ThinkingLevel, textChangesJSON)
				if deltaErr != nil {
					log.Printf("Failed to get OCR Delta abstract description[iteration: %d]: %v", iteration, deltaErr)
				}
			}
		}
	}

	if ctx.Err() != nil {
		return nil, ctx.Err()
	}

	boundingBoxesJSON := boundingBoxArrayToJSONString(findBoundingBoxes(screenshotImg))
	cursorPosJSON, _ := getCursorPositionJSON()

	var ocrNearCursor string
	if includeCursorOCR {
		_, cursorY := getCursorPosition()
		rect := image.Rect(0, max(0, cursorY-23), grayscale.Bounds().Max.X, min(cursorY+23, grayscale.Bounds().Max.Y))
		imgUnderCursor := image.NewGray(rect)
		draw.Draw(imgUnderCursor, imgUnderCursor.Bounds(), grayscale, rect.Min, draw.Src)
		ocrNearCursor = ocr.OCRtoJSONString(ocr.OCR(imgUnderCursor))
	}

	return &ScreenObservation{
		Screenshot:         screenshotImg,
		Grayscale:          grayscale,
		ColorsDistribution: colorsDist,
		X11WindowsJSON:     x11WindowsData,
		DetectedWindows:    detectedWindowsJSON,
		OCRResultsJSON:     ocrResultsJSON,
		TextChangesJSON:    textChangesJSON,
		TextChangesSummary: textChangesSummary,
		BoundingBoxesJSON:  boundingBoxesJSON,
		CursorPositionJSON: cursorPosJSON,
		OCRNearCursorJSON:  ocrNearCursor,
	}, nil
}

func executeSubtaskActions(ctx context.Context, task *Task, subtaskID int, actions []actionpkg.Action) error {
	actionExecutor := actionpkg.DefaultExecutor()
	execCtx := &actionpkg.ExecutionContext{
		Actions:  actions,
		Executor: actionExecutor,
	}

	for i, act := range actions {
		if ctx.Err() != nil {
			return ctx.Err()
		}

		UpdateAction(task.ID, subtaskID, i, act)

		actionData := actionpkg.ToVerboseMap(act)
		actionData["actionId"] = i
		BroadcastExecutionEngineUpdate("actionUpdate", map[string]interface{}{
			"taskId":      task.ID,
			"subtaskId":   subtaskID,
			"actionIndex": i,
			"action":      actionData,
		})

		log.Printf("Preparing to execute action %d: %s", i, actionpkg.FormatVerbose(act))
		if !sleepWithContext(ctx, 100*time.Millisecond) {
			return ctx.Err()
		}

		execCtx.Index = i
		res, execErr := actionExecutor.Execute(execCtx, &actions[i])
		if execErr != nil {
			log.Printf("Error executing action %s: %v", actionpkg.FormatVerbose(act), execErr)
		}
		if res.StopIteration {
			break
		}
	}
	return nil
}

// Helper functions that use the proper mouse package functions
func getCursorPositionJSON() (string, error) {
	return mouse.GetCursorPositionJSON()
}

func getCursorPosition() (int, int) {
	return mouse.GetCursorPosition()
}

func breakGoalIntoSubtasks(ctx context.Context, provider, model, thinkingLevel, goal string) ([]SubTask, error) {
	llmSubtasks, err := llm.BreakGoalIntoSubtasks(ctx, provider, model, thinkingLevel, goal, token.AddTokensAndSendUpdate)
	if err != nil {
		return nil, err
	}

	subtasks := make([]SubTask, len(llmSubtasks))
	for i, subtask := range llmSubtasks {
		subtasks[i] = SubTask{
			Id:          subtask.Id,
			Description: subtask.Description,
		}
	}
	return subtasks, nil
}

func replanSubtasks(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, verifierFeedback, ocrJSON, windowsJSON string) ([]SubTask, error) {
	llmSubtasks, err := llm.ReplanSubtasks(ctx, provider, model, thinkingLevel, mainGoal, completedSubtasks, verifierFeedback, ocrJSON, windowsJSON, token.AddTokensAndSendUpdate)
	if err != nil {
		return nil, err
	}

	subtasks := make([]SubTask, len(llmSubtasks))
	for i, subtask := range llmSubtasks {
		subtasks[i] = SubTask{
			Id:          subtask.Id,
			Description: subtask.Description,
		}
	}
	return subtasks, nil
}

func getX11WindowsData() (string, error) {
	display := *config.Display
	x11WindowsJSON, err := x11.GetX11WindowsWithDisplay(display)
	if err != nil {
		return "[]", err
	}
	return x11WindowsJSON, nil
}

func findBoundingBoxes(img image.Image) []imagepkg.BoundingBox {
	return imagepkg.FindBoundingBoxes(img)
}

func boundingBoxArrayToJSONString(bbArray []imagepkg.BoundingBox) string {
	return imagepkg.BoundingBoxArrayToJSONString(bbArray)
}

func sendMessageToLLM(ctx context.Context, provider, model, thinkingLevel, artifactsDir, prompt string, bboxes string, ocrContext string, ocrDelta string, prevExecutedCommands string, iteration int64, prevCursorPosJSONString string, allWindowsJSONString string, x11WindowsData string, colorsDistribution string) ([]actionpkg.Action, string, error) {
	return llm.SendMessageToLLM(ctx, provider, model, thinkingLevel, artifactsDir, prompt, bboxes, ocrContext, ocrDelta, prevExecutedCommands, iteration, prevCursorPosJSONString, allWindowsJSONString, x11WindowsData, colorsDistribution)
}

func getOCRDeltaAbstractDescription(ctx context.Context, provider, model, thinkingLevel, ocrDelta string) (string, error) {
	return llm.GetOCRDeltaAbstractDescription(ctx, provider, model, thinkingLevel, ocrDelta, token.AddTokensAndSendUpdate)
}

func isGoalAchieved(ctx context.Context, provider, model, thinkingLevel, goal string, bboxes string, ocrJSONString string, ocrDelta string, ocrDeltaAbstract string, prevActionsJSONString string, iteration int64, prevCursorPositionJSONString string, allWindowsJSONString string, currentCursorPosition string, ocrDataNearTheCursor string, colorsDistributionBeforeAction string, colorsDistribution string) (bool, string, string) {
	return llm.IsGoalAchieved(ctx, provider, model, thinkingLevel, goal, bboxes, ocrJSONString, ocrDelta, ocrDeltaAbstract, prevActionsJSONString, iteration, prevCursorPositionJSONString, allWindowsJSONString, currentCursorPosition, ocrDataNearTheCursor, colorsDistributionBeforeAction, colorsDistribution, token.AddTokensAndSendUpdate)
}

func isMainGoalAchieved(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, bboxes string, ocrJSONString string, ocrDelta string, ocrDeltaAbstract string, prevActionsJSONString string, iteration int64, prevCursorPositionJSONString string, allWindowsJSONString string, currentCursorPosition string, ocrDataNearTheCursor string, colorsDistributionBeforeAction string, colorsDistribution string) (bool, string, string) {
	return llm.IsMainGoalAchieved(ctx, provider, model, thinkingLevel, mainGoal, completedSubtasks, bboxes, ocrJSONString, ocrDelta, ocrDeltaAbstract, prevActionsJSONString, iteration, prevCursorPositionJSONString, allWindowsJSONString, currentCursorPosition, ocrDataNearTheCursor, colorsDistributionBeforeAction, colorsDistribution, token.AddTokensAndSendUpdate)
}

func max(a, b int) int {
	if a > b {
		return a
	}
	return b
}

func min(a, b int) int {
	if a < b {
		return a
	}
	return b
}
