package task

import (
	"context"
	"strings"
	"testing"
	"time"

	actionpkg "useless-agent/internal/action"
)

func newTestTask(goal string) *Task {
	ctx, cancel := context.WithCancel(context.Background())
	return &Task{
		ID:         "task-test-1",
		Status:     "in-progress",
		Message:    goal,
		Provider:   "zai",
		Model:      "glm-5.3",
		Context:    ctx,
		CancelFunc: cancel,
	}
}

func newBaseTestDeps(statuses *[]string) ExecutionDeps {
	return ExecutionDeps{
		PrepareArtifactsDir: func(taskID string) (string, error) { return "/tmp/test-artifacts", nil },
		CaptureObservation: func(ctx context.Context, task *Task, previousOCR string, iteration int64, includeCursorOCR bool) (*ScreenObservation, error) {
			return &ScreenObservation{
				ColorsDistribution: `[]`,
				X11WindowsJSON:     `[]`,
				DetectedWindows:    `[]`,
				OCRResultsJSON:     `[]`,
				BoundingBoxesJSON:  `[]`,
				CursorPositionJSON: `{"x":100,"y":100}`,
			}, nil
		},
		GetCursorPositionJSON: func() (string, error) { return `{"x":100,"y":100}`, nil },
		SendMessageToLLM: func(ctx context.Context, provider, model, thinkingLevel, artifactsDir, prompt, bboxes, ocrContext, ocrDelta, prevExecutedCommands string, iteration int64, prevCursorPosJSONString, allWindowsJSONString, x11WindowsData, colorsDistribution string) ([]actionpkg.Action, string, error) {
			return []actionpkg.Action{{Seq: 1, Code: "cl"}}, `[{"i":1,"a":"cl"}]`, nil
		},
		ExecuteActions: func(ctx context.Context, task *Task, subtaskID int, actions []actionpkg.Action) error {
			return nil
		},
		Sleep: func(ctx context.Context, d time.Duration) bool { return true },
		UpdateTaskStatus: func(taskID, status, message string) {
			*statuses = append(*statuses, status)
		},
		UpdateSubtask:     func(taskID string, subtaskID int, description string, isActive bool, actions []actionpkg.Action) {},
		BroadcastUpdate:   func(updateType string, data interface{}) {},
		CleanupUserAssist: func(taskID string) {},
		GetUserAssist:     func(taskID string) *UserAssistMessage { return nil },
	}
}

func TestExecuteTask_DoesNotCompletePrematurelyAfterOneSubtask_ReplansToMainGoal(t *testing.T) {
	task := newTestTask("open firefox and navigate to example.com")
	var statuses []string
	deps := newBaseTestDeps(&statuses)

	// Initial plan only returns 1 subtask (simulating incomplete initial breakdown).
	deps.BreakGoalIntoSubtasks = func(ctx context.Context, provider, model, thinkingLevel, goal string) ([]SubTask, error) {
		return []SubTask{{Id: 1, Description: "click Applications menu"}}, nil
	}

	var executedSubtasks []string
	deps.VerifySubtask = func(ctx context.Context, provider, model, thinkingLevel, subtaskGoal, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		executedSubtasks = append(executedSubtasks, subtaskGoal)
		return true, "subtask done", ""
	}

	mainVerifyCalls := 0
	deps.VerifyMainGoal = func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		mainVerifyCalls++
		if mainVerifyCalls == 1 {
			return false, "Applications menu is open, but Firefox is not open yet", "click Web Browser"
		}
		return true, "Firefox is open at example.com", ""
	}

	replanCalls := 0
	deps.ReplanSubtasks = func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, verifierFeedback, ocrJSON, windowsJSON string) ([]SubTask, error) {
		replanCalls++
		return []SubTask{
			{Id: 1, Description: "click Web Browser"},
			{Id: 2, Description: "type example.com and press enter"},
		}, nil
	}

	executeTaskWithDeps(task, deps)

	if mainVerifyCalls != 2 {
		t.Fatalf("expected 2 main goal verification calls, got %d", mainVerifyCalls)
	}
	if replanCalls != 1 {
		t.Fatalf("expected 1 replan call, got %d", replanCalls)
	}
	if len(executedSubtasks) != 3 {
		t.Fatalf("expected 3 subtasks executed, got %d: %v", len(executedSubtasks), executedSubtasks)
	}
	if len(statuses) == 0 || statuses[len(statuses)-1] != "completed" {
		t.Fatalf("expected final status 'completed', got %v", statuses)
	}
}

func TestExecuteTask_PropagatesNextPromptOnRetry(t *testing.T) {
	task := newTestTask("open terminal")
	var statuses []string
	deps := newBaseTestDeps(&statuses)

	deps.BreakGoalIntoSubtasks = func(ctx context.Context, provider, model, thinkingLevel, goal string) ([]SubTask, error) {
		return []SubTask{{Id: 1, Description: "click terminal icon"}}, nil
	}

	var promptsSeen []string
	deps.SendMessageToLLM = func(ctx context.Context, provider, model, thinkingLevel, artifactsDir, prompt, bboxes, ocrContext, ocrDelta, prevExecutedCommands string, iteration int64, prevCursorPosJSONString, allWindowsJSONString, x11WindowsData, colorsDistribution string) ([]actionpkg.Action, string, error) {
		promptsSeen = append(promptsSeen, prompt)
		return []actionpkg.Action{{Seq: 1, Code: "cl"}}, `[{"i":1,"a":"cl"}]`, nil
	}

	subtaskCalls := 0
	deps.VerifySubtask = func(ctx context.Context, provider, model, thinkingLevel, subtaskGoal, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		subtaskCalls++
		if subtaskCalls == 1 {
			return false, "missed the icon", "click slightly lower at y=1050"
		}
		return true, "terminal opened", ""
	}

	deps.VerifyMainGoal = func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		return true, "terminal is open", ""
	}

	executeTaskWithDeps(task, deps)

	if len(promptsSeen) != 2 {
		t.Fatalf("expected 2 LLM calls, got %d", len(promptsSeen))
	}
	if !strings.Contains(promptsSeen[1], "click slightly lower at y=1050") {
		t.Fatalf("expected second prompt to include retry feedback, got: %s", promptsSeen[1])
	}
}

func TestExecuteTask_FailsBrokenWhenMainGoalNeverAchieved(t *testing.T) {
	task := newTestTask("impossible goal")
	var statuses []string
	deps := newBaseTestDeps(&statuses)

	deps.BreakGoalIntoSubtasks = func(ctx context.Context, provider, model, thinkingLevel, goal string) ([]SubTask, error) {
		return []SubTask{{Id: 1, Description: "step 1"}}, nil
	}
	deps.VerifySubtask = func(ctx context.Context, provider, model, thinkingLevel, subtaskGoal, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		return true, "step done", ""
	}
	deps.VerifyMainGoal = func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, bboxes, ocrJSON, ocrDelta, ocrDeltaAbstract, prevActionsJSON string, iteration int64, prevCursorPos, allWindowsJSON, currentCursorPos, ocrNearCursor, colorsBefore, colorsAfter string) (bool, string, string) {
		return false, "still not achieved", "try again"
	}
	deps.ReplanSubtasks = func(ctx context.Context, provider, model, thinkingLevel, mainGoal string, completedSubtasks []string, verifierFeedback, ocrJSON, windowsJSON string) ([]SubTask, error) {
		return []SubTask{{Id: 1, Description: "retry step"}}, nil
	}

	executeTaskWithDeps(task, deps)

	if len(statuses) == 0 || statuses[len(statuses)-1] != "broken" {
		t.Fatalf("expected final status 'broken', got %v", statuses)
	}
}
