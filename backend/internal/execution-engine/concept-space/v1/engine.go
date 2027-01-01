package conceptspace

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"log"
	"math"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/go-vgo/robotgo"
	"thunderhead/internal/config"
	executionengine "thunderhead/internal/execution-engine"
	"thunderhead/internal/mouse"
	"thunderhead/internal/screenshot"
)

// Engine is the Concept space execution engine (version 1).
type Engine struct{}

// New returns the Concept space engine.
func New() executionengine.Engine { return Engine{} }

// LLMOptional marks the engine as able to run without any LLM credentials.
func (Engine) LLMOptional() bool { return true }

// Info returns the engine identity.
func (Engine) Info() executionengine.Info {
	return executionengine.Info{Name: EngineName, Version: EngineVersion, Description: EngineDescription, IsDefault: true}
}

// Run executes a task on the concept space.
func (Engine) Run(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies) error {
	if deps == nil || deps.Reporter == nil || deps.Session == nil {
		return fmt.Errorf("execution engine dependencies are incomplete: Reporter is required")
	}
	if task == nil {
		return fmt.Errorf("execution engine task is nil")
	}
	// The previous answer's box on the desktop is taken down before anything
	// is observed: a solid box over the windows would hide what this step
	// reads.
	DismissMessage()
	s, err := Default()
	if err != nil {
		return fmt.Errorf("open concept space: %w", err)
	}
	// Everything this task changed in memory (its goals and their progress,
	// the facts and constraints it kept, what it learned) is written before
	// the task ends: a restart right after it must not lose the outcome. Goals
	// are completed after the last action's own flush, so without this a
	// finished task came back "in-progress" from SQLite.
	defer func() {
		if err := s.Flush(); err != nil {
			logf("flush after task: %v", err)
		}
	}()
	// A crashed browser tab is restored as soon as it is seen, even when no
	// task is running: the crash watcher looks at the screen while the engine
	// is idle (a running task restores a crash page it meets itself).
	s.StartCrashWatch(deps.Session.CaptureScreenshot, deps.Session.WindowsJSON, sessionActuator(deps.Session))
	request := strings.TrimSpace(task.Message)
	// "undo" takes the previous task back: its actions are inverted.
	if isUndo(request) && task.PreviousTaskID != "" {
		chain := &chainReporter{Reporter: deps.Reporter}
		chain.Reporter.UpdateSubtask(task.ID, 1, "Undo the previous task", true, nil)
		if err := undoPrevious(ctx, task, deps, s); err != nil {
			// "nothing to take back" is an answer to the undo, not a
			// failure: the report says plainly what (if anything) could not
			// be taken back and why.
			if strings.HasPrefix(err.Error(), "nothing to take back") {
				chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, err.Error())
				return nil
			}
			chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, err.Error())
			return err
		}
		return nil
	}
	// The semantic reading of the message: what kind of message it is, the
	// goals, preferences and constraints it states, what it refers to, and the
	// appearance it describes (a soft prior for the visual probers).
	frame := ParseSemantics(s.graph, request)
	// A correction ("i mean go to /home/root", "I said open Downloads", "no,
	// the left one") replaces the previous request: the rest of the message
	// is what the user meant, done instead of the previous place or subject
	// (never both: going to the old folder and then the new one would undo
	// the correction). The correction is read with the same resolver, and
	// when it names no action of its own ("the left one") it is the previous
	// request done differently.
	if task.PreviousMessage != "" && task.PreviousMessage != request {
		if rest, ok := CorrectionRest(request); ok {
			// A correction of what was clicked on a page ("no, at the sha512
			// one") is the previous page request done differently: the rest
			// alone names no action and has no page context ("one" would be
			// read as a digit 1 button).
			fixed, fixedOK := "", false
			if pageElementKindWord(task.PreviousMessage) != "" && leadingActionWord(rest) == "" {
				fixed, fixedOK = CompleteCorrection(s.graph, rest, task.PreviousMessage)
			}
			if fixedOK {
				logf("correction %q read as %q (the previous request done differently)", request, fixed)
				request = fixed
				frame = ParseSemantics(s.graph, request)
			} else if ResolveLocalCtx(s.graph, rest, ResolveContext{}) != nil {
				logf("correction %q read as %q (replaces the previous request %q)", request, rest, task.PreviousMessage)
				request = rest
				frame = ParseSemantics(s.graph, request)
			} else if fixed, ok := CompleteCorrection(s.graph, rest, task.PreviousMessage); ok {
				logf("correction %q read as %q (the previous request done differently)", request, fixed)
				request = fixed
				frame = ParseSemantics(s.graph, request)
			}
		}
	}
	// A follow-up ("close it", "maximize", "make it bigger", "again") names
	// no subject: it is what the previous request was about.
	// A question is never completed with the previous subject: it asks about
	// what it names ("which user is logged in?" is not about the last window).
	// Nor is a statement that only keeps something ("remember that my
	// favorite color is blue", "never close the terminal"): its "that" is not
	// the previous window. Neither is a request that creates its own named
	// thing: "create a new file called todo.txt" after "open a file manager"
	// names its own object (appending the previous subject made a file called
	// "todo.txt file manager").
	if task.PreviousMessage != "" && task.PreviousMessage != request && !semanticOnlyKind(frame) && parseQuestion(request, "", "") == nil && !namesOwnItem(request) {
		if effective, ok := CompleteFollowupWith(s.graph, s.Memory(), request, task.PreviousMessage); ok {
			logf("follow-up %q read as %q (subject from the previous request or memory)", request, effective)
			request = effective
			frame = ParseSemantics(s.graph, request)
		}
	}
	// "continue"/"resume": pick up the next goal left undone. The resumed
	// goal becomes the parent of this task's goal, so finishing the task
	// finishes it.
	var resumedGoal *Goal
	if isResumeRequest(request) {
		if cmd, goal, ok, msg := resumeRequest(s); ok {
			logf("resume %q read as %q (the next goal left undone)", request, cmd)
			request = cmd
			resumedGoal = goal
			frame = ParseSemantics(s.graph, request)
		} else {
			return finishSemanticTask(s, task, deps, request, frame, msg)
		}
	}
	// Feedback with a correction ("no, the left one") is the previous request
	// done differently: it is run as that corrected follow-up, before the
	// feedback is only stored.
	if frame.Feedback != nil && frame.Feedback.Correction != "" && task.PreviousMessage != "" {
		if corrected, ok := CompleteCorrection(s.graph, frame.Feedback.Correction, task.PreviousMessage); ok {
			logf("feedback correction %q read as %q", frame.Feedback.Correction, corrected)
			request = corrected
			frame = ParseSemantics(s.graph, request)
		}
	}
	// A message that only states something to keep (a goal, a preference, a
	// constraint, a request to remember, feedback) is applied to semantic
	// memory and answered: there is no desktop action in it.
	if semanticOnlyKind(frame) {
		return finishSemanticTask(s, task, deps, request, frame, "")
	}
	// A remembered name or place ("my project folder" → /root/projects) is put
	// into the request before it is read, so the task acts on the real place
	// the user named. A question is left as asked: it is answered from what
	// was kept ("what is my favorite color?").
	if frame.Kind != SemQuestion {
		if expanded, ok := s.Memory().ExpandRemembered(request); ok {
			logf("remembered name expanded in %q: %q", request, expanded)
			request = expanded
			frame = ParseSemantics(s.graph, request)
		}
	}
	task.Subject = request
	// A request that names several tasks ("open a menu and click settings")
	// is executed as the tasks it names, in order.
	clauses := Clauses(request)
	// Everything the message says becomes memory (goal mentions, names,
	// preferences...); the task itself becomes a goal whose clauses are its
	// subgoals.
	s.Memory().ApplySemantics(frame, task.ID, "")
	hints := frame.Visual
	taskGoal := taskGoalFor(s, task.ID, request, frame)
	if resumedGoal != nil && taskGoal != nil {
		// Finishing the resumed task finishes the goal it was resumed for.
		s.Memory().UpdateGoal(taskGoal.ID, func(g *Goal) { g.ParentID = resumedGoal.ID })
	}
	// A request that is one calculation ("calculate 5 + 5", "what is 12 / 3",
	// "press 4 + 4") is done on the calculator as a calculation — its keys,
	// =, the result read from the display and shown — never as "press 5,
	// press 5" (the + was dropped and 55 shown as success).
	if expr, ok := calcExpr(request); ok {
		sub := subgoalFor(s, task.ID, taskGoal, request, frame)
		rn := calcRunner(s, task.ID, request, deps.Reporter, deps.Session)
		res, err := rn.calculate(ctx, expr)
		if err != nil {
			failGoalIf(s.Memory(), sub, err.Error())
			failGoalIf(s.Memory(), taskGoal, err.Error())
			deps.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, err.Error())
			return err
		}
		completeGoalIf(s.Memory(), sub, res.Display)
		completeGoalIf(s.Memory(), taskGoal, res.Display)
		answerCalc(ctx, s, deps, fmt.Sprintf("%s = %s", expr, res.Display))
		deps.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, fmt.Sprintf("%s: the display reads %s", expr, res.Display))
		return nil
	}
	// A key of the calculator that works on the number shown ("square root of
	// 16", "press percent", "negate"): pressed on the calculator, the display
	// read back — the request names a function, not an action of the graph.
	if key := calcUnaryKeyRequest(request); key != "" {
		sub := subgoalFor(s, task.ID, taskGoal, request, frame)
		rn := calcRunner(s, task.ID, request, deps.Reporter, deps.Session)
		res := &Resolution{ConceptID: key, ConceptName: shortName(key), ActionID: "act.press", ActionName: "press", ActOn: key, Params: map[string]any{}}
		if err := rn.pressCalcKey(ctx, res, key); err != nil {
			failGoalIf(s.Memory(), sub, err.Error())
			failGoalIf(s.Memory(), taskGoal, err.Error())
			return err
		}
		completeGoalIf(s.Memory(), sub, "pressed")
		completeGoalIf(s.Memory(), taskGoal, "pressed")
		return nil
	}
	// An operation alone with a number ("divide by 4", "multiply by 3", "add
	// 6") continues the calculation from what the calculator shows — the
	// result remembered, else the display itself (opened when none is on
	// screen), as a person pressing the keys would.
	if op, num, ok := calcBareOperation(request); ok {
		sub := subgoalFor(s, task.ID, taskGoal, request, frame)
		rn := calcRunner(s, task.ID, request, deps.Reporter, deps.Session)
		start := ""
		if f, ok := s.Memory().GetFact("last.calc"); ok {
			if v, _ := f.Value.(string); isNumericReading(strings.TrimSpace(v)) {
				start = strings.TrimSpace(v)
			}
		}
		if start == "" {
			if win, err := rn.findCalculator(ctx); err == nil {
				_ = win
				if o := rn.observe(ctx, true); o != nil {
					rn.ensureCalcDisplay(ctx, o)
					if d := strings.TrimSpace(readDisplay(o, rn.calcDisplay(o))); isNumericReading(d) {
						start = d
					}
				}
			}
		}
		if start == "" {
			start = "0"
		}
		expr := fmt.Sprintf("%s%c%s", start, op, num)
		if _, ok := calcValue(expr); !ok {
			return nil
		}
		deps.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Calculate %s (from the calculator's display)", expr), true, nil)
		res, err := rn.calculate(ctx, expr)
		if err != nil {
			failGoalIf(s.Memory(), sub, err.Error())
			failGoalIf(s.Memory(), taskGoal, err.Error())
			deps.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, err.Error())
			return err
		}
		completeGoalIf(s.Memory(), sub, res.Display)
		completeGoalIf(s.Memory(), taskGoal, res.Display)
		answerCalc(ctx, s, deps, fmt.Sprintf("%s = %s", expr, res.Display))
		deps.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, fmt.Sprintf("%s: the display reads %s", expr, res.Display))
		return nil
	}
	if len(clauses) > 1 || hasConditionalClause(clauses) {
		// The chain is one task: its status is reported once, when the last
		// clause is done (or a clause failed and the rest were abandoned),
		// never after the first.
		chain := &chainReporter{Reporter: deps.Reporter}
		cdeps := *deps
		cdeps.Reporter = chain
		var results []string
		var last *Resolution
		// The folder or file a step of the chain just made: the next step can
		// refer to it with "it" ("create a file in it", "list it").
		var lastCreated *createdThing
		// "open terminal and update packages": the terminal the request opened
		// is where its commands are run, visibly, not on the host in the back.
		inTerminal := false
		// A series of calculations ("calculate 5 + 5 then 8 * 45 then compare
		// which one is bigger"): each calculation is done on the calculator and
		// its result kept; a comparison of them is answered.
		var calcResults []calcResult
		for i, clause := range clauses {
			origClause := clause
			cFrame := ParseSemantics(s.graph, clause)
			// A clause that only states something to keep (a preference, a
			// constraint, a request to remember) is applied to memory between
			// the steps, never executed.
			if semanticOnlyKind(cFrame) {
				created := s.Memory().ApplySemantics(cFrame, task.ID, "")
				msg := semanticConfirmation(cFrame, created)
				sub := subgoalFor(s, task.ID, taskGoal, clause, cFrame)
				completeGoalIf(s.Memory(), sub, msg)
				results = append(results, fmt.Sprintf("%d. %s — %s", i+1, clause, msg))
				continue
			}
			if expr, ok := calcExpr(clause); ok {
				sub := subgoalFor(s, task.ID, taskGoal, clause, cFrame)
				chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Task %d of %d: calculate %s", i+1, len(clauses), expr), true, nil)
				rn := calcRunner(s, task.ID, "calculate "+expr, cdeps.Reporter, cdeps.Session)
				res, err := rn.calculate(ctx, expr)
				if err != nil {
					failGoalIf(s.Memory(), sub, err.Error())
					failGoalIf(s.Memory(), taskGoal, err.Error())
					results = append(results, fmt.Sprintf("%d. %s — %v", i+1, clause, err))
					chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, strings.Join(results, "; "))
					return fmt.Errorf("%s", strings.Join(results, "; "))
				}
				completeGoalIf(s.Memory(), sub, res.Display)
				calcResults = append(calcResults, res)
				results = append(results, fmt.Sprintf("%d. %s — %s", i+1, clause, res.Display))
				continue
			}
			// "calculate 100 then divide by 4": a clause that is only an
			// operation and a number continues from the result before it.
			if op, num, ok := calcBareOperation(clause); ok && len(calcResults) > 0 {
				last := strings.TrimSpace(calcResults[len(calcResults)-1].Display)
				if isNumericReading(last) {
					expr := fmt.Sprintf("%s%c%s", last, op, num)
					sub := subgoalFor(s, task.ID, taskGoal, clause, cFrame)
					chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Task %d of %d: calculate %s", i+1, len(clauses), expr), true, nil)
					rn := calcRunner(s, task.ID, "calculate "+expr, cdeps.Reporter, cdeps.Session)
					res, err := rn.calculate(ctx, expr)
					if err != nil {
						failGoalIf(s.Memory(), sub, err.Error())
						failGoalIf(s.Memory(), taskGoal, err.Error())
						results = append(results, fmt.Sprintf("%d. %s — %v", i+1, clause, err))
						chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, strings.Join(results, "; "))
						return fmt.Errorf("%s", strings.Join(results, "; "))
					}
					completeGoalIf(s.Memory(), sub, res.Display)
					calcResults = append(calcResults, res)
					results = append(results, fmt.Sprintf("%d. %s — %s", i+1, clause, res.Display))
					continue
				}
			}
			if len(calcResults) > 0 && compareRe.MatchString(clause) {
				chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Task %d of %d: %s", i+1, len(clauses), clause), true, nil)
				answer := compareResults(calcResults, clause)
				results = append(results, fmt.Sprintf("%d. %s — %s", i+1, clause, answer))
				answerCalc(ctx, s, &cdeps, answer)
				completeGoalIf(s.Memory(), taskGoal, answer)
				chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, strings.Join(results, "; "))
				return nil
			}
			// A conditional clause ("if the terminal is open, close it" /
			// "close the terminal if it is open"): the condition is checked
			// against the screen right before its step, and the step is only
			// done when the condition holds.
			reportClause := origClause
			condNote := ""
			if action, cond, negate, isCond := splitConditionalClause(clause); isCond {
				holds, subjName, why, ok := conditionHoldsNow(ctx, s, deps, cond, negate, action)
				if ok {
					if !holds {
						sub := subgoalFor(s, task.ID, taskGoal, origClause, ParseSemantics(s.graph, origClause))
						msg := fmt.Sprintf("not done: %s", why)
						completeGoalIf(s.Memory(), sub, msg)
						chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Task %d of %d: %s", i+1, len(clauses), origClause), true, nil)
						results = append(results, fmt.Sprintf("%d. %s — %s", i+1, origClause, msg))
						continue
					}
					// The condition holds: do the step it guards, on the thing
					// the condition is about ("close it" → close the terminal).
					act := action
					if hasBarePronoun(act) && subjName != "" {
						act = replacePronoun(act, subjName)
					} else if subjName != "" && ResolveLocalCtx(s.graph, act, ResolveContext{Whole: request}) == nil {
						if eff, ok2 := completeWith(s.graph, act, subjName, ""); ok2 {
							act = eff
						}
					}
					logf("conditional %q: %s → %q", origClause, why, act)
					clause = act
					cFrame = ParseSemantics(s.graph, clause)
					condNote = " (" + why + ")"
				}
			}
			// "open terminal and using its window cover half of the
			// calculator": "its window" is the window of the thing the step
			// before was about (the terminal that was just opened).
			if last != nil && strings.Contains(strings.ToLower(clause), "its window") {
				clause = replaceItsWindow(clause, last.ConceptName)
				cFrame = ParseSemantics(s.graph, clause)
			}
			// "search what is vlc, go to its official website": a possessive
			// ("its website") is the thing the step before was about — the
			// topic of a web search, the program of a program step.
			if eff, ok := possessiveRequest(clause, resolutionSubject(s.graph, last)); ok {
				logf("clause %q read as %q (possessive from the step before)", clause, eff)
				clause = eff
				cFrame = ParseSemantics(s.graph, clause)
			}
			// "search for linux kernel, open the official website": a bare
			// "the official website" after a search is the website of the
			// search's subject.
			if subj := resolutionSubject(s.graph, last); subj != "" && bareOfficialSite(clause) {
				if eff := withOfficialSiteOf(clause, subj); eff != clause {
					logf("clause %q read as %q (official website of the step before)", clause, eff)
					clause = eff
					cFrame = ParseSemantics(s.graph, clause)
				}
			}
			// "open the menu and close it": a bare pronoun is the thing the
			// task before was about. A clause that names no target of its own
			// ("type ls" after "open a terminal") is done on the same thing.
			if hasBarePronoun(clause) {
				if tgt := pronounTarget(clause, last, lastCreated); tgt != "" && !clauseOwnsPronounObject(s.graph, clause) {
					clause = replacePronoun(clause, tgt)
					cFrame = ParseSemantics(s.graph, clause)
				}
			} else if last != nil && ResolveLocalCtx(s.graph, clause, ResolveContext{Whole: request}) == nil && leadingActionWord(clause) != "" {
				if eff, ok := completeWith(s.graph, clause, last.ConceptName, whereOf(last)); ok {
					logf("clause %q read as %q (subject from the step before)", clause, eff)
					clause = eff
					cFrame = ParseSemantics(s.graph, clause)
				}
			}
			// "move one terminal to the left and one to the right": the
			// second clause names only the thing and the side; the placement
			// verb of the step before carries over, so it is a move to that
			// side and not a press of the arrow key.
			if eff, ok := carriedPlacementClause(s.graph, clause, last, request); ok {
				logf("clause %q read as %q (the placement of the step before)", clause, eff)
				clause = eff
				cFrame = ParseSemantics(s.graph, clause)
			}
			// The report names the step as it was read once it was completed
			// ("list it" → "list /root/alpha"), so the user sees what was done.
			if condNote == "" && clause != origClause {
				reportClause = clause
			}
			sub := subgoalFor(s, task.ID, taskGoal, clause, cFrame)
			chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Task %d of %d: %s", i+1, len(clauses), clause), true, nil)
			// "type example.org in the address bar and press enter": the
			// address-bar way already typed the address and pressed Enter to
			// open the site. The trailing "press enter" is what that step
			// did — it is reported done, never pressed again (or reported
			// broken after the page had already loaded).
			if last != nil && clauseIsBareEnter(s.graph, clause) && stepSubmittedWithEnter(s.graph, last) {
				msg := "already done by the step before: the address was submitted with Enter"
				completeGoalIf(s.Memory(), sub, msg)
				results = append(results, fmt.Sprintf("%d. %s — %s", i+1, origClause, msg))
				continue
			}
			res, err := runOneInContext(ctx, task, &cdeps, s, clause, i+1, len(clauses), inTerminal, request, hints)
			if err == nil {
				// A step that says done while the file it named is not on disk
				// did not do its work: stop the chain here instead of letting
				// the steps after it build on nothing.
				if verr := verifyStepOnDisk(res); verr != nil {
					err = verr
				}
			}
			if err == nil && res != nil {
				if r_namesTerminal(s, res) {
					inTerminal = true
				} else if resNamesOtherProgram(s, res) {
					inTerminal = false
				}
				last = res
				if made := createdThingFrom(s, res); made != nil {
					lastCreated = made
				}
			}
			if err != nil {
				failGoalIf(s.Memory(), sub, err.Error())
				failGoalIf(s.Memory(), taskGoal, err.Error())
				results = append(results, fmt.Sprintf("%d. %s — %s", i+1, reportClause, err.Error()))
				for j := i + 1; j < len(clauses); j++ {
					results = append(results, fmt.Sprintf("%d. %s — not tried: the step before it failed", j+1, clauses[j]))
				}
				chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, strings.Join(results, "; "))
				return fmt.Errorf("%s", strings.Join(results, "; "))
			}
			if chain.ended {
				// The user stepped in during this clause and the task ended
				// with what they asked: the rest of the chain is not run.
				completeGoalIf(s.Memory(), sub, chain.lastDetail)
				if chain.lastStatus == executionengine.StatusCompleted {
					completeGoalIf(s.Memory(), taskGoal, chain.lastDetail)
				} else {
					failGoalIf(s.Memory(), taskGoal, chain.lastDetail)
				}
				results = append(results, fmt.Sprintf("%d. %s — replaced by the user's assist: %s", i+1, clause, chain.lastDetail))
				chain.Reporter.UpdateTaskStatus(task.ID, chain.lastStatus, strings.Join(results, "; "))
				return nil
			}
			// What the clause reported (the count it read, the file's text,
			// what it made) is kept in the task's answer: "done" alone hides
			// the very thing the user asked to see.
			if d := chain.takeClauseDetail(); d != "" {
				if len(d) > 400 {
					d = d[:400] + "…"
				}
				completeGoalIf(s.Memory(), sub, d)
				results = append(results, fmt.Sprintf("%d. %s — %s%s", i+1, reportClause, d, condNote))
			} else {
				completeGoalIf(s.Memory(), sub, "done")
				results = append(results, fmt.Sprintf("%d. %s — done%s", i+1, reportClause, condNote))
			}
		}
		completeGoalIf(s.Memory(), taskGoal, strings.Join(results, "; "))
		chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, strings.Join(results, "; "))
		return nil
	}
	sub := subgoalFor(s, task.ID, taskGoal, request, frame)
	_, err = runOne(ctx, task, deps, s, request, 1, 1, false, hints)
	if err != nil {
		failGoalIf(s.Memory(), sub, err.Error())
		failGoalIf(s.Memory(), taskGoal, err.Error())
	} else {
		completeGoalIf(s.Memory(), sub, "done")
		completeGoalIf(s.Memory(), taskGoal, "done")
	}
	return err
}

// siteShownFor returns how long the address bar has shown the expected site
// without interruption (the clock restarts when another site is shown).
func (r *Runner) siteShownFor(shown, want string) time.Duration {
	if r.siteShownAt == nil {
		r.siteShownAt = map[string]time.Time{}
	}
	if !siteShownMatches(shown, want) {
		delete(r.siteShownAt, want)
		return 0
	}
	if t, ok := r.siteShownAt[want]; ok {
		return time.Since(t)
	}
	r.siteShownAt[want] = time.Now()
	return 0
}

// r_namesBrowser reports whether the resolution works in the web browser open
// now: a site or its page, the browser's tabs, its address bar or its window.
func r_namesBrowser(res *Resolution) bool {
	if res == nil {
		return false
	}
	inBrowser := func(id string) bool {
		if id == "" {
			return false
		}
		switch id {
		case "desktop.web-browser", "browser.window", "browser.chrome":
			return true
		}
		return strings.HasPrefix(id, "browser.") || strings.HasPrefix(id, "web.")
	}
	return inBrowser(res.ConceptID) || inBrowser(res.ActOn)
}

// browserPageHook reports whether the browser window is to be brought to the
// front before the request is acted on: a request that works in the browser
// open now, never "open a browser" itself (its covered window is brought
// forward where an already-open program is).
func browserPageHook(res *Resolution) bool {
	if res == nil {
		return false
	}
	if res.ActionID == "act.open" && res.ConceptID == "desktop.web-browser" {
		return false
	}
	return r_namesBrowser(res)
}

// r_namesTerminal reports whether the resolution is about a terminal.
func r_namesTerminal(s *Space, res *Resolution) bool {
	return s.graph.IsA(res.ConceptID, "desktop.terminal") || s.graph.IsA(res.ActOn, "desktop.terminal")
}

// requestNamesTerminal reports whether the request itself names a terminal
// ("update the packages in the terminal").
func requestNamesTerminal(s *Space, request string) bool {
	for _, w := range wordSplit.FindAllString(strings.ToLower(request), -1) {
		if w == "terminal" || w == "console" || w == "shell" {
			return true
		}
	}
	return false
}

// steerByAssist reads a user-assist message waiting for this task, if any,
// and makes it the task: the message is read as a follow-up of the request
// ("no, the left one" → "… the left one") and run in this task's place.
// done tells whether the task ended with it.
func (r *Runner) steerByAssist(ctx context.Context) (bool, error) {
	if r.deps.Reporter == nil || ctx.Err() != nil {
		return false, nil
	}
	msg, ok := r.deps.Reporter.GetUserAssist(r.deps.TaskID)
	if !ok || strings.TrimSpace(msg) == "" {
		return false, nil
	}
	msg = strings.TrimSpace(msg)
	if eff, ok := completeAssistWith(r.s.graph, r.s.Memory(), msg, r.deps.Context, r.deps.Request); ok {
		r.event("assist", r.ep.Target.ConceptID, "", fmt.Sprintf("user assist %q read as %q (a follow-up of this task)", msg, eff))
		msg = eff
	} else {
		r.event("assist", r.ep.Target.ConceptID, "", fmt.Sprintf("user assist %q: the task changes to it", msg))
	}
	r.subtask(2, "User assist: "+msg, true, nil)
	r.closeAfter(ctx, r.plan)
	r.deps.Reporter.CleanupUserAssist(r.deps.TaskID)
	// The same task, a new request: a runner for it, on the same host
	// capabilities, with the same task id so the report stays the task's.
	rd := r.deps
	rd.Request = msg
	rd.Context = msg
	rd.Actuator = r.raw
	nr := NewRunner(rd)
	if err := nr.Run(ctx); err != nil {
		return true, err
	}
	if nep := nr.Episode(); nep != nil && nep.Outcome != "" && nep.Outcome != executionengine.StatusCompleted {
		return true, fmt.Errorf("%s", nep.Summary)
	}
	return true, nil
}

// wantsAnother reports whether the request asks for one more of a thing that
// may already be there ("open another terminal", "a second window").
func wantsAnother(request string) bool {
	for _, w := range wordSplit.FindAllString(strings.ToLower(request), -1) {
		switch w {
		case "another", "second", "third", "fourth", "new", "additional", "extra", "more", "again":
			return true
		}
	}
	return false
}

// chainReporter forwards progress but holds back the task status: a chain
// of tasks is one task, reported when the chain is done.
type chainReporter struct {
	executionengine.Reporter
	ended      bool // a user assist ended the task during a clause (set by steerByAssist)
	lastStatus string
	lastDetail string
	// clauseDetail is what the clause last run reported (its own finish):
	// kept for the chain's final report (what the clause actually did or
	// answered — the count read off the terminal, the file's text), never
	// forwarded as the task's status on its own.
	clauseDetail string
}

func (c *chainReporter) UpdateTaskStatus(taskID, status, message string) {
	c.clauseDetail = message
}

// takeClauseDetail returns what the last clause reported and clears it.
func (c *chainReporter) takeClauseDetail() string {
	d := c.clauseDetail
	c.clauseDetail = ""
	return d
}

// hasBarePronoun reports whether a clause says "it", "them" or "that".
func hasBarePronoun(clause string) bool {
	for _, w := range wordSplit.FindAllString(strings.ToLower(clause), -1) {
		if w == "it" || w == "them" || w == "that" || w == "one" || w == "him" || w == "her" {
			return true
		}
	}
	return false
}

// replacePronoun puts the thing the previous task was about in place of
// its pronoun.
func replacePronoun(clause, name string) string {
	for _, p := range []string{" it ", " them ", " that ", " one ", " him ", " her "} {
		if i := strings.Index(" "+clause+" ", p); i >= 0 {
			padded := " " + clause + " "
			return strings.TrimSpace(padded[:i] + " " + name + " " + padded[i+len(p):])
		}
	}
	return clause + " " + name
}

// namesOwnItem reports whether a request creates a thing it names itself
// ("create a new file called todo.txt", "make a folder named reports"): it
// has its own object and takes no subject from the previous request.
func namesOwnItem(request string) bool {
	low := strings.ToLower(request)
	if !strings.Contains(low, "create") && !strings.Contains(low, "make") && !strings.Contains(low, "new") {
		return false
	}
	for _, phrase := range []string{" called ", " named ", " with the name "} {
		if strings.Contains(low, phrase) {
			return true
		}
	}
	return false
}

// replaceItsWindow puts the thing the previous step was about in place of
// "its" before "window": "using its window cover half of the calculator"
// after "open terminal" is using the terminal's window.
func replaceItsWindow(clause, name string) string {
	if name == "" {
		return clause
	}
	low := strings.ToLower(clause)
	i := strings.Index(low, "its window")
	if i < 0 {
		return clause
	}
	return strings.TrimSpace(clause[:i] + name + " window" + clause[i+len("its window"):])
}

// runOne executes one task (one clause of a request) on the concept space.
func runOne(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies, s *Space, request string, index, total int, inTerminal bool, hints *VisualHints) (*Resolution, error) {
	return runOneInContext(ctx, task, deps, s, request, index, total, inTerminal, request, hints)
}

// runOneInContext runs one clause of a request; contextOf is the whole request
// (what a user-assist follow-up during the clause is about). hints is the
// appearance the request described, handed to the visual probers.
func runOneInContext(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies, s *Space, request string, index, total int, inTerminal bool, contextOf string, hints *VisualHints) (*Resolution, error) {
	return runOnePart(ctx, task, deps, s, request, index, total, inTerminal, contextOf, hints, false)
}

// runOneUndo runs one inverse step of an undo: it is the user's own explicit
// request to take the action back, so a remembered constraint does not block
// it.
func runOneUndo(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies, s *Space, request string, index, total int, contextOf string) (*Resolution, error) {
	return runOnePart(ctx, task, deps, s, request, index, total, false, contextOf, nil, true)
}

func runOnePart(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies, s *Space, request string, index, total int, inTerminal bool, contextOf string, hints *VisualHints, undo bool) (*Resolution, error) {
	r := NewRunner(RunnerDeps{
		Space:           s,
		TaskID:          task.ID,
		Request:         request,
		Context:         contextOf,
		Previous:        task.PreviousMessage,
		PreferTerminal:  inTerminal,
		BehindTheScenes: behindTheScenes(contextOf),
		Undo:            undo,
		Hints:           hints,
		Reporter:        deps.Reporter,
		LLM:             deps.LLM,
		Provider:        task.Provider,
		Model:           task.Model,
		Thinking:        task.ThinkingLevel,
		Capture:         deps.Session.CaptureScreenshot,
		// The cursor as the X server reports it (not a library's memory of
		// where it meant to put it).
		Cursor: sessionCursor(deps.Session),
		// The engine's own window-manager snapshot (client list, frames,
		// shaded windows) rather than the host's window list.
		Windows:  deps.Session.WindowsJSON,
		Actuator: sessionActuator(deps.Session),
		LLMRequests: func(n int) {
			if n > 0 {
				deps.Reporter.AddTokens(n)
			}
		},
	})
	if err := r.Run(ctx); err != nil {
		return r.Episode().Target, err
	}
	// A task can end "broken" without an error return (the outcome is in the
	// episode): a step that did not do what it was asked must not look done
	// to the task that called it.
	if ep := r.Episode(); ep != nil && ep.Outcome != "" && ep.Outcome != executionengine.StatusCompleted {
		return ep.Target, fmt.Errorf("%s", ep.Summary)
	}
	return r.Episode().Target, nil
}

func init() { executionengine.Register(New()) }

// sessionCursor reads the cursor from the session (the X server's own
// position) when the session answers.
func sessionCursor(sess executionengine.Session) func() (image.Point, bool) {
	if sess == nil {
		return HostCursor
	}
	return func() (image.Point, bool) {
		x, y := sess.CursorPosition()
		return image.Pt(x, y), true
	}
}

// sessionActuator is the input a task acts through: the host's real
// keyboard and mouse, or the actuator a session provides for a synthetic
// desktop (a session that implements TaskActuator()).
func sessionActuator(sess executionengine.Session) Actuator {
	if sess != nil {
		if ap, ok := sess.(interface{ TaskActuator() Actuator }); ok {
			if a := ap.TaskActuator(); a != nil {
				return a
			}
		}
	}
	return HostActuator{}
}

// calcRunner builds the runner a calculation (and the answer shown for it)
// runs in: the session's screen, windows, cursor and input — the live
// desktop in production, a synthetic one in tests.
func calcRunner(s *Space, taskID, request string, rep executionengine.Reporter, sess executionengine.Session) *Runner {
	deps := RunnerDeps{Space: s, TaskID: taskID, Request: request, Reporter: rep, NoSentinel: true,
		Capture: HostCapture, Cursor: HostCursor, Windows: HostWindows, Actuator: HostActuator{}}
	if sess != nil {
		deps.Capture = sess.CaptureScreenshot
		deps.Windows = sess.WindowsJSON
		deps.Cursor = sessionCursor(sess)
		deps.Actuator = sessionActuator(sess)
	}
	return NewRunner(deps)
}

// Actuator performs primitive actions on the desktop.
type Actuator interface {
	Click(ctx context.Context, x, y int) error
	DoubleClick(ctx context.Context, x, y int) error
	RightClick(ctx context.Context, x, y int) error
	MoveTo(ctx context.Context, x, y int) error
	TypeText(ctx context.Context, text string) error
	TapKey(ctx context.Context, key string, mods []string) error
	Scroll(ctx context.Context, x, y, amount int) error
	DragTo(ctx context.Context, x, y, toX, toY int) error
	Run(ctx context.Context, command string) error
	// RunSync runs a command to completion and reports a non-zero exit as an error.
	RunSync(ctx context.Context, command string) error
}

// HostActuator performs primitive actions through robotgo and the shell.
type HostActuator struct{}

// mouseTo puts the cursor on a point before an action, and makes sure it
// got there: a click lands where the cursor is, not where it was told to go.
// mouseTo moves the cursor to (x, y) and confirms it against the X server.
// It returns false when the pointer did not get there: nothing is clicked then.
func mouseTo(x, y int) bool {
	if err := movePointer(x, y); err != nil {
		logf("%v", err)
		return false
	}
	return true
}

// mouseToLibrary is the input library's own motion (the fallback after a warp).
func mouseToLibrary(x, y int) {
	robotgo.Move(x, y)
	robotgo.MoveSmooth(x, y)
}

func robotgoToggleUp() error { return robotgo.Toggle("left", "up") }

// Click moves to (x,y) and left-clicks.
func (HostActuator) Click(ctx context.Context, x, y int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("click at (%d,%d) not sent: the mouse could not be moved there", x, y)
	}
	return robotgo.Click("left")
}

// DoubleClick moves to (x,y) and double-clicks.
func (HostActuator) DoubleClick(ctx context.Context, x, y int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("double-click at (%d,%d) not sent: the mouse could not be moved there", x, y)
	}
	return robotgo.MultiClick("left", 2)
}

// RightClick moves to (x,y) and right-clicks.
func (HostActuator) RightClick(ctx context.Context, x, y int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("right-click at (%d,%d) not sent: the mouse could not be moved there", x, y)
	}
	// The press and the release go out back to back (no pause between them):
	// Chromium's tab strip opens its context menu on a right click that is
	// not held — a press held for 10ms or more opens no menu at all
	// (measured: 0ms opens it, 10/20/40/60ms do not).
	if err := robotgo.Toggle("right", "down"); err != nil {
		return robotgo.Click("right")
	}
	return robotgo.Toggle("right", "up")
}

// MoveTo moves the cursor.
func (HostActuator) MoveTo(ctx context.Context, x, y int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("mouse could not be moved to (%d,%d)", x, y)
	}
	return nil
}

// TypeText types text.
func (HostActuator) TypeText(ctx context.Context, text string) error {
	if text == "" {
		return nil
	}
	return robotgo.TypeStr(text)
}

// TapKey presses a key with optional modifiers ("f4" with ["alt"]).
func (HostActuator) TapKey(ctx context.Context, key string, mods []string) error {
	args := make([]any, 0, len(mods))
	for _, m := range mods {
		args = append(args, m)
	}
	return robotgo.KeyTap(key, args...)
}

// Scroll turns the wheel at (x,y); a negative amount scrolls down.
func (HostActuator) Scroll(ctx context.Context, x, y, amount int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("scroll at (%d,%d) not sent: the mouse could not be moved there", x, y)
	}
	return robotgo.ScrollSmooth(amount)
}

// DragTo presses at (x,y), drags in smooth steps, and releases at (toX,toY).
// Explicit press -> stepped move -> release is far more reliable on X11 WMs
// (xfwm4, kwin, mutter) than robotgo.DragSmooth alone.
func (HostActuator) DragTo(ctx context.Context, x, y, toX, toY int) error {
	if !mouseTo(x, y) {
		return fmt.Errorf("drag from (%d,%d) not started: the mouse could not be moved there", x, y)
	}
	if err := robotgo.Toggle("left", "down"); err != nil {
		return err
	}
	defer func() { _ = robotgo.Toggle("left", "up") }()
	time.Sleep(60 * time.Millisecond)
	const steps = 14
	for i := 1; i <= steps; i++ {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		nx := x + (toX-x)*i/steps
		ny := y + (toY-y)*i/steps
		_ = warpPointer(nx, ny)
		time.Sleep(14 * time.Millisecond)
	}
	time.Sleep(60 * time.Millisecond)
	if cx, cy, err := pointerPosition(); err == nil && (abs64(cx-toX) > 2 || abs64(cy-toY) > 2) {
		// The pointer did not follow: the drag is released where it is.
		_ = robotgo.Toggle("left", "up")
		return fmt.Errorf("drag did not reach (%d,%d): the pointer is at (%d,%d)", toX, toY, cx, cy)
	}
	return nil
}

// RunSync runs a command to completion (for commands whose success is their
// exit status: making a folder, installing a package).
func (HostActuator) RunSync(ctx context.Context, command string) error {
	sessionEnvOnce.Do(func() {
		if addr := sessionBusAddress(); addr != "" {
			_ = os.Setenv("DBUS_SESSION_BUS_ADDRESS", addr)
		}
	})
	cmd := exec.CommandContext(ctx, "sh", "-c", command)
	cmd.Env = append(os.Environ(), "DISPLAY="+*config.Display)
	// A command killed on timeout takes its children with it: sh -c spawns
	// the tool (apt-get, dnf…), and killing the shell alone would leave the
	// tool running behind the next step.
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Cancel = func() error {
		if cmd.Process == nil {
			return nil
		}
		return syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL)
	}
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("%s: %v: %s", command, err, strings.TrimSpace(string(out)))
	}
	return nil
}

// sessionEnvOnce caches the session bus of the desktop session once found.
var sessionEnvOnce sync.Once

// Run executes a command line on this computer, the way a user would in a
// terminal: in the desktop's session (its session bus, when one is found),
// detached from the engine so that programs keep running.
//
// A command that dies within a moment is an error, with what it printed: a
// program whose wrapper finds nothing to start (a snap stub on a machine
// without snapd, a missing interpreter) ends at once and no window ever
// appears for it — waiting ten seconds for a window that cannot come and
// then trying menu ways hid the real cause.
func (HostActuator) Run(ctx context.Context, command string) error {
	sessionEnvOnce.Do(func() {
		if addr := sessionBusAddress(); addr != "" {
			_ = os.Setenv("DBUS_SESSION_BUS_ADDRESS", addr)
		}
	})
	cmd := exec.CommandContext(ctx, "sh", "-c", command)
	cmd.Env = append(os.Environ(), "DISPLAY="+*config.Display)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	var out bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &out
	if err := cmd.Start(); err != nil {
		return err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	select {
	case err := <-done:
		if err != nil {
			return fmt.Errorf("%s: %v: %s", command, err, strings.TrimSpace(out.String()))
		}
		return nil
	case <-time.After(700 * time.Millisecond):
		return nil // still running: the program is up
	}
}

// sessionBusAddress finds the D-Bus session bus of the running desktop: the
// address most of the session's processes carry in their environment.
func sessionBusAddress() string {
	counts := map[string]int{}
	entries, err := os.ReadDir("/proc")
	if err != nil {
		return ""
	}
	for _, e := range entries {
		if !e.IsDir() {
			continue
		}
		for _, c := range e.Name() {
			if c < '0' || c > '9' {
				break
			}
		}
		raw, err := os.ReadFile(filepath.Join("/proc", e.Name(), "environ"))
		if err != nil {
			continue
		}
		for _, kv := range strings.Split(string(raw), "\x00") {
			if strings.HasPrefix(kv, "DBUS_SESSION_BUS_ADDRESS=") && strings.Contains(kv, "unix:") {
				counts[strings.TrimPrefix(kv, "DBUS_SESSION_BUS_ADDRESS=")]++
			}
		}
	}
	best, bestN := "", 0
	for addr, n := range counts {
		if n > bestN {
			best, bestN = addr, n
		}
	}
	return best
}

// HostCapture captures the X11 screen.
func HostCapture(ctx context.Context) (image.Image, error) {
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	return screenshot.CaptureX11Screenshot()
}

// HostCursor returns the cursor position.
func HostCursor() (image.Point, bool) {
	if p, err := X11CursorPosition(); err == nil {
		return image.Pt(p.X, p.Y), true
	}
	x, y := mouse.GetCursorPosition()
	return image.Pt(x, y), true
}

// HostWindows returns the X11 window snapshot of the configured display.
func HostWindows(ctx context.Context) (string, error) {
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	return X11Snapshot(*config.Display)
}

// RunnerDeps are the host capabilities and tunables of one engine run.
type RunnerDeps struct {
	Space    *Space
	TaskID   string
	Request  string
	Reporter executionengine.Reporter
	LLM      executionengine.LLM
	Provider string
	Model    string
	Thinking string

	Capture         func(ctx context.Context) (image.Image, error)
	Cursor          func() (image.Point, bool)
	Windows         func(ctx context.Context) (string, error)
	Actuator        Actuator
	MaxTime         time.Duration // the time budget of a task: rounds of trying stop here
	NoSentinel      bool          // do not start background entropy probing (tests)
	PreferTerminal  bool          // run commands inside a terminal window when one is there (the request opened one for it)
	BehindTheScenes bool          // the request asked to work without showing it (in the background): skip the human-observer filter
	Undo            bool          // the step is the inverse of an action the user asked to take back: done as asked, even against a standing constraint
	Context         string        // the whole request the clause Request belongs to: what a user-assist follow-up is about
	Previous        string        // the user's message before this request (a follow-up's subject: "click it again")
	Hints           *VisualHints  // the appearance the request described ("a little blue rectangle"): a soft prior for the visual probers

	PollBase          time.Duration        // first poll interval while verifying
	PollMax           time.Duration        // largest poll interval
	RetryDelay        time.Duration        // delay between recognition attempts
	MaxAttempts       int                  // instances tried per task
	RecognizeAttempts int                  // observations per recognition
	Emit              func(snap *Snapshot) // snapshot sink (defaults to Reporter.Emit)
	LLMRequests       func(n int)          // token accounting hook
}

// Runner drives one episode: resolve, observe, recognize, act, verify, learn.
type Runner struct {
	deps                   RunnerDeps
	ctx                    context.Context // the task's context (steps wait on it)
	fsStepRes              *Resolution     // the file-system step running now (finish records its effect)
	fsStepWinsBefore       []uint32        // application windows before that step
	lastDialogCheck        time.Time       // the dialog guard looks at most every 1.5 s
	saveDialogNote         string          // why a close stopped at a "Save changes?" dialog (untitled: not closed, nothing discarded)
	lastSaveChoice         string          // how the last "Save changes?" dialog was answered: save / discard / cancel
	savedBeforeClose       bool            // the document was saved before its window closed
	discardedBeforeClose   bool            // the changes were discarded (as asked) before the window closed
	hostX11                bool            // the window list is the real X display's (tests give a complete fake one)
	hostActuator           bool            // the actuator drives the real desktop (tests give a fake one)
	lastActionAt           time.Time       // the engine's last action (screen changes right after it are expected)
	s                      *Space
	ep                     *Episode
	seq                    int
	lastEmit               time.Time
	failed                 []Rect       // instances that already failed (skipped by later attempts)
	recogRef               *Observation // frame the recognition of the current attempt used
	rep                    *Instance    // representative instance (icon/launcher) the current way acts on
	lastLightAt            time.Time    // capture time of the last frame used by a light observation
	bestChain              []*ChainItem
	bestPost               float64
	bestReason             string
	selectorMiss           string               // why the request's selector words picked nothing on screen (set by recognize)
	before                 []*Instance          // windows identified before the action of the current attempt
	seen                   []*Instance          // everything identified on the last full observation (the on-screen summary is a capped view of it)
	raw                    Actuator             // the actuator under the stepping guard (the guard itself uses it)
	produced               map[string]bool      // things already brought on screen by reaching for them
	reached                map[string]bool      // ways whose missing piece was already reached for once
	kindNames              map[string][]string  // memo of programKindNames (the window manager's names of a concept's programs)
	plan                   Plan                 // the way of the current attempt
	categoryTried          map[Rect]bool        // menu categories already opened for a representative (one try each)
	parkedAt               image.Point          // where the pointer waits between actions (a quiet spot)
	lastActed              Rect                 // the thing last acted on: the pointer waits near it
	typedRef               *Observation         // frame right after a command was typed in a terminal: its output is what changes after it
	actRef                 *Observation         // the frame right before the action: what the acted thing looked like (its box's entropy is compared before and after)
	typedRect              Rect                 // the terminal the command was typed in
	openBaseline           int                  // windows of the program already on screen when an open began
	x11Before              []x11Window          // the window manager's windows before the action of the current attempt
	termOwned              bool                 // a terminal window this runner opened for visible commands: closed when done
	lastSessionDialogCheck time.Time            // the session-dialog check runs at most once a second
	siteShownAt            map[string]time.Time // when the address bar first showed each expected site (a page that keeps animating never settles)
	downloadSiteDomain     string               // the official site shown when a program download started (its Linux route is the package)
	downloadSiteName       string
	interrupted            *interruption // something the plan did not open appeared during the action
	interruptDismissed     bool          // the unexpected dialog was already dismissed once for this attempt
	lastGeom               *windowGeom   // geometry the window manager reached for the current action (minimum size accepted etc.)
	bgHidden               []uint32      // windows minimized to uncover the desktop for a background change (shown again when the task ends)
	verifyNote             string        // what the download check said when a file was left unverified (no signature next to the link, no gpg)
}

// taskCtx is the task's context (a background context when it was not kept).
func (r *Runner) taskCtx() context.Context {
	if r.ctx != nil {
		return r.ctx
	}
	return context.Background()
}

// NewRunner creates a runner for one task.
func NewRunner(deps RunnerDeps) *Runner {
	if deps.PollBase <= 0 {
		deps.PollBase = 100 * time.Millisecond
	}
	if deps.PollMax <= 0 {
		deps.PollMax = 400 * time.Millisecond
	}
	if deps.RetryDelay <= 0 {
		deps.RetryDelay = 400 * time.Millisecond
	}
	if deps.MaxAttempts <= 0 {
		deps.MaxAttempts = 6
	}
	if waitScale != 1 && deps.MaxTime > 0 {
		// The task's time budget bounds the waits the engine makes (an
		// expectation window, a pause): it scales with them in the tests.
		deps.MaxTime = time.Duration(float64(deps.MaxTime) * waitScale)
	}
	// No artificial wall-clock deadline by default: tasks only stop when
	// completed, canceled by ctx, or when the engine itself decides it cannot
	// complete the goal (deps.MaxTime > 0 still honored when explicitly set).
	if deps.RecognizeAttempts <= 0 {
		deps.RecognizeAttempts = 3
	}
	if deps.Cursor == nil {
		deps.Cursor = func() (image.Point, bool) { return image.Point{}, false }
	}
	if deps.Emit == nil && deps.Reporter != nil {
		deps.Emit = func(snap *Snapshot) { deps.Reporter.Emit("conceptSpace", snap) }
	}
	s := deps.Space
	ep := &Episode{ID: fmt.Sprintf("ep-%d", time.Now().UnixNano()), TaskID: deps.TaskID, Request: deps.Request,
		Phase: PhaseResolve, StartedAt: time.Now(), UpdatedAt: time.Now()}
	r := &Runner{deps: deps, s: s, ep: ep, produced: map[string]bool{}, reached: map[string]bool{}}
	// Only the host's window list can miss the session's modal dialog (the
	// dialog guard reads the X tree directly then); a synthetic desktop's
	// list is complete as given and must not touch a real X display.
	r.hostX11 = deps.Windows != nil && reflect.ValueOf(deps.Windows).Pointer() == reflect.ValueOf(HostWindows).Pointer()
	switch deps.Actuator.(type) {
	case HostActuator, *HostActuator:
		r.hostActuator = true
	}
	if deps.Actuator != nil {
		r.raw = deps.Actuator
		r.deps.Actuator = &steppingActuator{Actuator: deps.Actuator, r: r} // every action is a step while investigating
	}
	s.SetCurrentEpisode(ep)
	return r
}

// Episode returns the runner's episode.
func (r *Runner) Episode() *Episode { return r.ep }

// Run executes the whole episode and reports a terminal task status. The
// goal is reached through the plans the concept graph offers for it; each
// plan is tried on recognized instances until an expectation confirms it.
func (r *Runner) Run(ctx context.Context) error {
	ep := r.ep
	r.ctx = ctx
	r.s.tasksActive.Add(1)
	defer r.s.tasksActive.Add(-1)
	if r.deps.Capture != nil && !r.deps.NoSentinel {
		r.s.StartSentinel(r.deps.Capture, DefaultSentinelConfig())
	}
	// The world timeline spans episodes: mark where this one begins so the
	// transitions it causes can be read as a stretch between two boundaries.
	r.s.Memory().RecordEvent("task-start", "", "", fmt.Sprintf("request: %s", ep.Request), 0)
	// The semantic reading of the clause (the whole request's reading is
	// already there when Engine.Run made the runner): the appearance it
	// describes becomes a soft prior for the visual probers, and what it says
	// (names, goals, preferences) is kept in semantic memory.
	if r.ep.Semantics == nil {
		r.ep.Semantics = ParseSemantics(r.s.graph, r.deps.Request)
	}
	// A request that works in the browser ("go to kernel.org") is connected
	// to the browser that is open now: the open browser is the current
	// context the request belongs to.
	r.bindSemanticContext(r.ep.Semantics)
	if r.deps.Hints != nil && !r.deps.Hints.Empty() {
		r.s.SetVisualHints(r.deps.Hints)
	} else if r.ep.Semantics != nil && r.ep.Semantics.Visual != nil {
		r.s.SetVisualHints(r.ep.Semantics.Visual)
	}
	if r.ep.Semantics != nil {
		r.s.Memory().ApplySemantics(r.ep.Semantics, r.deps.TaskID, r.ep.ID)
	}
	// A question about what the engine did or about what the user asked it
	// to keep ("what did you do?", "what is my favorite color?", "when is my
	// meeting?") is answered from the task memory and the semantic memory,
	// never by looking at the screen for an action to take.
	if text, ok := r.memoryRecallAnswer(); ok {
		return r.answerFromMemory(ctx, text)
	}
	// A crash-reporter dialog a program left on screen when it crashed after
	// an earlier task (GIMP's "GIMP Crash Debug" saying it crashed with a
	// fatal error, a browser's crash reporter) is closed before anything is
	// resolved or done: the request is about the desktop, not the crash
	// reporter — and left standing, the dialog would be taken for the window
	// a request names and the dialog guard would stop every way behind a
	// dialog the task did not open.
	if r.deps.Capture != nil && r.deps.Actuator != nil {
		if obs := r.observe(ctx, false); obs != nil {
			r.dismissStrayCrashReporters(ctx, obs)
		}
	}
	r.setPhase(PhaseResolve)
	r.subtask(1, "Resolve request → target concept", true, nil)
	res := r.resolve(ctx)
	// A question about a fact of the computer ("which version of kernel…?")
	// is read, not resolved as an action on the words ("logged in" is not
	// "unlock"): the fact concept is the target and its question the way.
	if q := parseQuestion(r.deps.Request, "", ""); q != nil && q.Kind == "fact" {
		name := q.About
		if c, ok := r.s.graph.Get(q.About); ok {
			name = c.Name
		}
		res = &Resolution{ConceptID: q.About, ConceptName: name, ActionID: "act.ask", ActionName: "ask", Confidence: 0.9, Params: map[string]any{}, Question: q, By: "local"}
		r.event("resolve", q.About, "local", "a question about the "+strings.ToLower(name)+": a fact the concept space knows how to read")
	}
	if res == nil {
		// A question about nothing in particular ("what is on the screen?").
		if q := parseQuestion(r.deps.Request, "", ""); q != nil {
			res = &Resolution{ConceptID: "display", ConceptName: "display", ActionID: "act.ask", ActionName: "ask", Confidence: 0.5, Params: map[string]any{}, Question: q, By: "local"}
		}
	}
	if res == nil {
		// A request no concept was named by may still be a command line or a
		// file-system job a person does at a shell prompt ("count the lines in
		// /root/notes.txt"): it is typed into the visible terminal.
		if did, err := r.terminalCommandStep(ctx, nil); did {
			return err
		}
		r.subtask(1, "Request could not be mapped to a concept", false, nil)
		return r.fail(ctx, "could not map the request to a known concept; known targets: "+strings.Join(r.taskableNames(), ", "))
	}
	// What the request names by state ("the downloaded archive", "the
	// unpacked folder", "there") is bound to what the earlier steps made.
	r.bindArtifactContext(res)
	ep.Target = res
	r.s.SetLookTarget(res.ConceptID)
	// A described look ("click the little blue rectangle", "show me where
	// you see the yellow circle") says what context it is looked for in: the
	// page the browser shows, the window the request names, else the screen.
	if kind, _ := res.Params["scope"].(string); kind != "" {
		win, _ := res.Params["window"].(string)
		r.s.SetLookScope(kind, win)
	} else {
		r.s.SetLookScope("", "")
	}
	goal := fmt.Sprintf("%s %s", res.ActionName, res.ConceptName)
	if res.ConceptID == "display" {
		goal = res.ActionName
	}
	r.subtask(1, fmt.Sprintf("%s (%s)", goal, res.By), false,
		map[string]interface{}{"action": "resolve", "actionSequenceId": 1, "inputString": fmt.Sprintf("%s / %s", res.ConceptID, res.ActionID)})
	r.event("resolve", res.ConceptID, "", fmt.Sprintf("%s (%s, p=%.2f)", goal, res.By, res.Confidence))

	// A request may name the action itself ("close all windows" is the
	// action close-all): what is meant is that action, on the whole desktop,
	// preserving any extracted parameters (such as "where": "left").
	if res.ConceptID != res.ActionID && r.s.graph.IsA(res.ConceptID, "action") {
		r.event("resolve", res.ConceptID, "", fmt.Sprintf("the request names the action itself: %s", res.ConceptID))
		res.ActionID, res.ActOn = res.ConceptID, ""
		if res.Params == nil {
			res.Params = map[string]any{}
		}
	}
	actOn := res.ActOn
	if actOn == "" {
		actOn = res.ConceptID
	}
	if r.s.graph.IsA(actOn, "action") {
		actOn = "display"
	}
	res.ActOn = actOn
	// A remembered constraint ("never close the terminal") is kept: a request
	// that would break it is refused before anything is tried. An explicit
	// undo ("undo that" right after the action) is the user asking for the
	// inverse, so it is done as asked.
	if blocked := r.s.Memory().ConstraintBlocks(res.ActionID, actOn); blocked != nil && !r.deps.Undo {
		why := fmt.Sprintf("not done: it would break what you asked me to keep (%q)", blocked.Text)
		r.event("judge", res.ConceptID, "", why)
		return r.fail(ctx, why)
	}
	// Before anything is tried: can this be at all, and what would a
	// mistake cost?
	if why := r.realism(res); why != "" {
		r.event("judge", res.ConceptID, "", why)
		return r.fail(ctx, why)
	}
	if level, why := r.criticality(res); criticalRank(level) >= 3 && !confirmed(r.deps.Request) {
		r.event("judge", res.ConceptID, "", fmt.Sprintf("refused without confirmation: %s", why))
		return r.fail(ctx, fmt.Sprintf("%s — %s. Nothing was done; ask again with an explicit confirmation to do it anyway", why, res.ActionName))
	}
	// Explicit unlock / log in request ("unlock", "unlock the lock screen").
	if res.ConceptID == "de.lock-screen" || res.ActionID == "act.unlock" {
		obs := r.observe(ctx, true)
		if obs == nil && ctx.Err() != nil {
			return r.cancel(ctx)
		}
		if !r.onScreen("de.lock-screen") || !lockScreenCovers(obs) {
			return r.finish(executionengine.StatusCompleted, "screen is already unlocked")
		}
		if r.unlockScreen(ctx) {
			return r.finish(executionengine.StatusCompleted, "unlocked the lock screen")
		}
		return r.fail(ctx, "lock screen is still active after unlock attempts")
	}
	// A question ("what time does the clock show", "how many windows are
	// open", "is the terminal running", "where is the terminal") asks for
	// information, not a change: the engine looks for the answer and reports
	// it — whatever the words would have resolved to as an action.
	if res.Question != nil {
		// A question about the shell itself ("how much disk space is free",
		// "what is the current directory") is asked at the terminal's prompt,
		// where the answer is shown and read (df, pwd).
		if did, err := r.terminalCommandStep(ctx, res); did {
			return err
		}
		return r.answer(ctx, res)
	}
	// Installing a program ("install firefox", "install a browser"): the
	// package manager puts it on the computer; it is then there to be opened.
	if res.ActionID == "act.install" && r.s.graph.IsA(actOn, "program") {
		return r.installProgram(ctx, res, actOn)
	}
	// Turning off what a program sends home when asked outright ("disable ai
	// in chrome", "disable telemetry in firefox", "protect privacy in
	// chrome"): its own policy file is written and read back.
	if res.ActionID == "act.protect-privacy" && r.s.graph.IsA(actOn, "program") {
		r.protectPrivacy(ctx, actOn)
		r.closeVisibleTerminal(ctx)
		done := false
		if f, ok := r.s.Memory().GetFact("privacy:" + actOn); ok {
			done, _ = f.Value.(bool)
		}
		if done {
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s policy file is in place (telemetry and AI features, on-device AI included, off)", r.ep.Request, res.ConceptName))
		}
		return r.fail(ctx, fmt.Sprintf("%s: the policy of the %s could not be written and read back, so its telemetry and AI features are not confirmed off", r.ep.Request, res.ConceptName))
	}
	// Updating the packages ("update packages", "upgrade packages"): a
	// person opens a terminal and runs the update there, visibly — it is not
	// done in the background unless the request asked to work behind the
	// scenes ("in the background", "without a terminal", "maximally").
	if (res.ActionID == "act.update" || res.ActionID == "act.upgrade") && !r.deps.BehindTheScenes {
		if handled, err := r.packageUpdateStep(ctx, res, actOn); handled {
			return err
		}
	}
	// Editing in Neovim when nvim is on screen in a terminal ("delete this
	// line in neovim" -> dd, "save and quit" -> :wq, "insert hello at the top"
	// -> ggIhello<Esc>): the keys are typed in the Neovim terminal and the
	// screen confirms the change.
	if did, err := r.neovimEditStep(ctx, res); did {
		return err
	}
	// Working with a downloaded file ("unpack the downloaded archive", "go to
	// the unpacked folder", "list files there"): unpacking happens in the
	// visible terminal, the folder is shown in the file manager, the files
	// shown there are read off the screen.
	if did, err := r.artifactStep(ctx, res); did {
		return err
	}
	// Working with the file system ("go to downloads", "list all
	// directories", "create dir wassup in /etc"): in the terminal that is
	// open (or named) at its prompt — cd, ls, mkdir — or in the file manager,
	// walked to the folder and verified before anything is made in it.
	if did, err := r.filesystemStep(ctx, res); did {
		return err
	}
	// Working in the text editor ("open /root/a.txt in a text editor", "write
	// this text: …", "save the file as /root/a.md", "go to the end"): the file
	// is opened by path, the text typed into the editor's window, and saving
	// goes through the editor's own Save / Save As dialog and is checked on
	// disk. Running a script ("run /root/hello.sh") is typed in the terminal.
	if did, err := r.editorStep(ctx, res); did {
		return err
	}
	if did, err := r.scriptStep(ctx, res); did {
		return err
	}
	// A language's interactive prompt ("open python repl", "open a python
	// shell"): a terminal running python3, its >>> prompt on screen.
	if did, err := r.interpreterStep(ctx, res); did {
		return err
	}
	// A program that runs inside a terminal (vim, neovim, nano, htop): it has
	// no window of its own — the window is the terminal's — so it is opened in
	// a terminal (an idle one reused) and confirmed by its screen inside that
	// terminal, never by a window named after it.
	if did, err := r.terminalProgramStep(ctx, res); did {
		return err
	}
	// The official website of a program ("go to VLC's official website"):
	// the site Wikipedia names, opened from the search results or by its
	// address.
	if did, err := r.officialWebsiteStep(ctx, res); did {
		return err
	}
	// Downloading a program ("download gimp installer"): its package fetched
	// by the distribution's package manager (no install), else its installer
	// from the official website validated against Wikipedia.
	if did, err := r.downloadProgramStep(ctx, res); did {
		return err
	}
	// Privacy: before a program that collects data (telemetry, AI features)
	// is opened, what it sends home is turned off — the concept space knows
	// the program's own way to do it. (A program that is not installed yet
	// is hardened by the install, right after it lands.)
	if res.ActionID == "act.open" && r.s.graph.IsA(actOn, "program") && actOn != "program" && r.anyCommandInstalled(actOn) {
		r.protectPrivacy(ctx, actOn)
		r.closeVisibleTerminal(ctx)
	}
	// Opening several instances ("open 3 calculators"): one after the other,
	// each placed where it can be seen.
	if n, _ := res.Params["count"].(int); res.ActionID == "act.open" && n > 1 && r.s.graph.IsA(actOn, "program") {
		return r.openMany(ctx, res, actOn, n)
	}
	// Acting on an entry of an open menu ("open applications menu and click
	// settings", "hover over settings", "open multimedia" in the open
	// applications menu): the pointer goes into the entry first, then the
	// entry is clicked or hovered, and the outcome is verified on the screen
	// — the submenu/settings window opening, never a menu that merely
	// closed. Tried before an unknown program launch: "open multimedia" with
	// the menu open is its entry, not a program to install or run.
	if handled, err := r.menuEntryStep(ctx, res, actOn); handled {
		return err
	}
	// Unknown/unlisted program launch ("launch spotify", "open nonexistentapp"):
	// probe PATH and .desktop entries locally before wasting time on screen retries.
	if unk, _ := res.Params["unknownProgram"].(bool); unk && (res.ActionID == "act.open" || res.ActionID == "act.run") {
		return r.handleUnknownProgram(ctx, res)
	}
	// Search: a question or a search "on the web" ("search what is vlc") is
	// looked up in the browser's search engine; a file or folder name is
	// searched on this computer's disk ("find config.json in file system").
	if (res.ActionID == "act.find" || res.ActionID == "act.search") && res.Params["query"] != nil {
		if web, _ := res.Params["web"].(bool); web {
			return r.webSearch(ctx, res)
		}
		return r.findInFilesystem(ctx, res)
	}
	// A lock screen hides the desktop: get past it before anything is tried
	// (every action, a clock popup included), and fail clearly when it
	// cannot be unlocked.
	if !r.unlockIfLocked(ctx) {
		return r.fail(ctx, "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked")
	}
	// A request that works in the browser (a site, its page, the browser's
	// tabs and address bar): another window — a maximized player or editor —
	// may cover the browser, and a browser handed an address by command does
	// not raise its own window (the page loads behind the window on top and
	// is never seen in the address bar, so the open looks failed and is tried
	// again — a new tab on every try). A person brings the browser window to
	// the front first; "open a browser" is about the program itself, whose
	// covered window is brought forward where an already-open program is.
	if browserPageHook(res) {
		r.bringToFront(ctx, "desktop.web-browser", "web browser")
	}
	// Showing the time / panel clock ("show time", "show time on the panel", "what time is it").
	if (res.ConceptID == "de.panel-clock" || res.ConceptID == "time" || res.ConceptID == "fn.show-time") && (res.ActionID == "act.open" || res.ActionID == "act.click" || res.ActionID == "act.ask") {
		return r.showTime(ctx, res)
	}
	// A window's taskbar button on the panel ("click the calculator button
	// on the panel", "minimize the calculator by clicking its taskbar
	// button", "click it again"): the button is clicked, never the
	// applications button beside it.
	if handled, err := r.taskbarButtonStep(ctx, res, actOn); handled {
		return err
	}
	// An image editor's own jobs (GIMP open: a new image, a shape drawn on
	// the canvas), done the way a person does them at its window.
	if did, err := r.imageEditorStep(ctx, res, actOn); did {
		return err
	}
	// Closing everything or closing/minimizing N windows.
	switch res.ActionID {
	case "act.close":
		if r.closingBrowserTab(res, actOn) {
			return r.closeBrowserTab(ctx, res)
		}
		// "close the clock popup", "close the calendar": a popup is closed
		// through the windows' path, which closes popups only — never the
		// program's window under it, whatever the pixels took for a dialog.
		if actOn != CWindow && actOn != "display" && actOn != "desktop" && popupOnlyRequest(r.deps.Request, res) {
			if handled, err := r.closePanelClockPopup(ctx, res); handled {
				return err
			}
			return r.closeWindows(ctx, res, 1, false, false)
		}
		if n, _ := res.Params["count"].(int); n > 0 {
			return r.closeWindows(ctx, res, n, false, false)
		}
		// "close" with nothing named: everything there is to close.
		if actOn == "display" || actOn == "desktop" {
			return r.closeAll(ctx, res, false, false)
		}
		// A window ("close the window", "close the right terminal window")
		// or a program ("close thunar", "close all thunar instances"): only
		// the requested program's own windows — all of them when the request
		// says "all"/"every", else one — through the window-closing path,
		// which never targets another program's window and never opens the
		// program to close it.
		if n, ok := r.closeWindowCount(res, actOn); ok {
			return r.closeWindows(ctx, res, n, false, false)
		}
	case "act.close-tab":
		// Closing a tab of a browser: the tab strip is read from the
		// browser's pixels and the tab is really gone before reporting it.
		if r.closingBrowserTab(res, actOn) {
			if newTab, _ := res.Params["newTab"].(bool); newTab {
				// "close new tabs", "close all new tabs", "close the new tab
				// on the right": the new-tab (blank) pages of the strip, each
				// shown and confirmed to be a new-tab page before it closes.
				return r.closeNewBrowserTabs(ctx, res)
			}
			if others, _ := res.Params["others"].(bool); others {
				// "close all tabs except the active one", "close other
				// tabs": every tab but the one shown goes, one at a time.
				return r.closeOtherBrowserTabs(ctx, res)
			}
			if n, _ := res.Params["count"].(int); n > 1 {
				previous, _ := res.Params["previous"].(bool)
				return r.closeBrowserTabs(ctx, res, n, previous)
			}
			if sel, _ := res.Params["select"].(string); sel != "" {
				return r.closeNamedBrowserTab(ctx, res) // "close the tab with kernel"
			}
			if pos, _ := res.Params["tabPos"].(string); pos != "" {
				return r.closeNamedBrowserTab(ctx, res) // "close the last tab", "close the active tab"
			}
			return r.closeBrowserTab(ctx, res)
		}
	case "act.new-tab":
		// "open a new tab", "open 2 new tabs": Ctrl+T once per tab, the tab
		// strip's count read before and after to confirm as many tabs were
		// added — the new tabs are verified on the strip, never by the key.
		if r.s.graph.IsA(actOn, "desktop.web-browser") || actOn == "desktop.web-browser" {
			if obs := r.actionObservation(); obs != nil && len(r.browserWindows(obs)) > 0 {
				return r.openBrowserTabs(ctx, res)
			}
		}
	case "act.reopen-closed-tab":
		// "reopen the closed tab": the browser's own way (Ctrl+Shift+T), the
		// strip read again afterwards.
		if r.s.graph.IsA(actOn, "browser.tab") || actOn == "browser.tab" {
			return r.reopenBrowserTab(ctx, res)
		}
	case "act.open-in-new-window":
		// "open a new window" with a browser on screen and nothing else
		// named: another window of the browser (Ctrl+N). The browser is
		// looked for on a fresh frame inside newBrowserWindow: a stale
		// observation (a frame taken before the browser showed, or while a
		// dialog was up) must never make the request fall through to
		// another program (Thunar's window) instead of the browser's own.
		if actOn == "display" || actOn == "" || actOn == "desktop.web-browser" || r.s.graph.IsA(actOn, "desktop.web-browser") {
			return r.newBrowserWindow(ctx, res)
		}
	case "act.move", "act.drag":
		// "move the python tab all the way to the right": the tab is carried
		// in the browser's strip by its label (not the window's frame).
		if (actOn == "browser.tab" || r.s.graph.IsA(actOn, "browser.tab")) && res.Params["tabPlace"] != nil {
			return r.moveBrowserTab(ctx, res)
		}
	case "act.click", "act.enable", "act.select":
		// "switch to the tab with wikipedia", "go to the next tab": the tab
		// is picked on the strip and shown by a click on its label.
		if (actOn == "browser.tab" || r.s.graph.IsA(actOn, "browser.tab")) && (res.Params["select"] != nil || res.Params["tabPos"] != nil) {
			return r.switchBrowserTab(ctx, res)
		}
	case "act.right-click":
		// "right click on the tab with wikipedia": the tab's own menu, opened
		// by a right click on its label (the generic instance path knows no
		// tab of the strip by name).
		if (actOn == "browser.tab" || r.s.graph.IsA(actOn, "browser.tab")) && (res.Params["select"] != nil || res.Params["tabPos"] != nil) {
			return r.rightClickBrowserTab(ctx, res)
		}
	case "act.switch-window":
		if (actOn == "browser.tab" || r.s.graph.IsA(actOn, "browser.tab")) && (res.Params["select"] != nil || res.Params["tabPos"] != nil) {
			return r.switchBrowserTab(ctx, res)
		}
		return r.switchToWindow(ctx, res, actOn)
	case "act.switch-workspace":
		return r.switchWorkspace(ctx, res)
	case "act.minimize":
		if n, _ := res.Params["count"].(int); n > 0 {
			return r.closeWindows(ctx, res, n, true, false)
		}
		if n, ok := r.closeWindowCount(res, actOn); ok {
			return r.closeWindows(ctx, res, n, true, false)
		}
	case "act.close-all", "act.close-others":
		// "close all windows except the terminal": the named program stays
		// open, everything else is closed.
		except := res.ActionID == "act.close-all" && saysExcept(r.deps.Request)
		return r.closeAll(ctx, res, false, res.ActionID == "act.close-others" || except)
	case "act.minimize-all", "act.show-desktop":
		return r.closeAll(ctx, res, true, false)
	case "act.reveal":
		// Something cannot be seen because something lies over it: close
		// what covers it, then look.
		if err := r.closeAll(ctx, res, false, false); err != nil {
			return err
		}
		return nil
	}
	// Windows placed relative to each other, one put over another, or
	// maximized along one axis: read from the window manager's list and
	// placed/verified together.
	switch res.ActionID {
	case "act.tile":
		return r.tileWindows(ctx, res, actOn)
	case "act.cover":
		return r.coverWindow(ctx, res, actOn)
	case "act.maximize":
		if axis, _ := res.Params["axis"].(string); axis != "" {
			return r.maximizeWindowAxis(ctx, res, axis)
		}
		// A window the window manager lists: maximizing is its own state
		// change, done by id — a window already maximized is left alone
		// (clicking its maximize button would toggle it back).
		if handled, err := r.maximizeWindowTarget(ctx, res, actOn); handled {
			return err
		}
	case "act.restore":
		if handled, err := r.restoreWindowTarget(ctx, res, actOn); handled {
			return err
		}
	}
	// Working the calculator itself: clearing it ("clear the calculator") and
	// pressing a number on its keys ("press 77832 on the calculator") are
	// done on its own keys and verified on its display.
	if handled, err := r.calculatorStep(ctx, res, actOn); handled {
		return err
	}
	// A program that runs with its window minimized is open: "open it" shows
	// that window again (its panel entry, else Alt+Tab) instead of starting
	// a second copy — and it is never reported as not open.
	if res.ActionID == "act.open" && r.s.graph.IsA(res.ConceptID, "program") {
		if obs := r.observe(ctx, true); obs != nil && ctx.Err() == nil {
			// How many of its windows were already there: an open that does
			// not confirm in time is not tried again once one more is on
			// screen (the program started; it was only slow to show).
			r.openBaseline = len(r.visibleProgramWindows(obs, res.ConceptID))
			if r.openBaseline == 0 {
				if min := r.minimizedWindows(obs, res.ConceptID, ""); len(min) > 0 {
					r.event("judge", res.ConceptID, "x11.windows", fmt.Sprintf("%s is running with %d minimized window(s): shown again instead of started twice", res.ConceptName, len(min)))
					if shown, via := r.showMinimized(ctx, res.ConceptID, res.ConceptName); shown {
						return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s was minimized; its window is shown again (%s)", ep.Request, res.ConceptName, via))
					}
					return r.fail(ctx, fmt.Sprintf("%s runs minimized (%s) but its window could not be shown again", res.ConceptName, x11Titles(min)))
				}
			}
		}
	}
	// A minimized window that is to be restored ("restore the terminal
	// window", "maximize the terminal"): it has nothing on screen to click;
	// the window manager brings it back by its id.
	if (res.ActionID == "act.restore" || res.ActionID == "act.maximize") && r.s.graph.IsA(res.ConceptID, "program") {
		if obs := r.observe(ctx, true); obs != nil && ctx.Err() == nil {
			if min := r.minimizedWindows(obs, res.ConceptID, ""); len(min) > 0 && len(r.visibleProgramWindows(obs, res.ConceptID)) == 0 {
				if ok, why := r.restoreMinimizedWindow(ctx, min[0], res.ConceptName); ok {
					return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s was minimized; %s", r.ep.Request, res.ConceptName, why))
				}
			}
		}
	}
	// A terminal whose child failed to start (the "Failed to execute child
	// process" dialog, or the empty window left after it) is not an open
	// terminal: the dialog is dismissed and the dead window closed before the
	// request is judged, so "open a terminal" opens a working one.
	if res.ActionID == "act.open" && r.s.graph.IsA(res.ConceptID, "program") && isTerminalConcept(r.s.graph, res.ConceptID) && !r.deps.BehindTheScenes {
		r.recoverDeadTerminals(ctx)
	}
	if already := r.alreadySo(ctx, res, actOn); already && !wantsAnother(r.deps.Context) {
		// Open but covered: the program's window is behind another one — a
		// person brings it to the front ("show me the terminal") instead of
		// leaving it hidden and claiming nothing is to be done.
		if res.ActionID == "act.open" && r.s.graph.IsA(res.ConceptID, "program") {
			if shown, why := r.bringToFront(ctx, res.ConceptID, res.ConceptName); shown {
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s was already open; %s", r.ep.Request, res.ConceptName, why))
			}
		}
		what := fmt.Sprintf("already so — %s is on screen, nothing to do", res.ConceptName)
		switch res.ActionID {
		case "act.close", "act.close-all", "act.minimize", "act.minimize-all", "act.show-desktop":
			what = fmt.Sprintf("nothing to %s — no %s is on screen", res.ActionName, res.ConceptName)
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", r.ep.Request, what))
	}
	// A program that refuses to run as root (VLC on root's desktop) would
	// end every way below in nothing: its known fix is applied first, in the
	// visible terminal (closed after), or the request fails at once with the
	// reason instead of trying ways that cannot work.
	if res.ActionID == "act.open" && r.s.graph.IsA(res.ConceptID, "program") && r.anyCommandInstalled(res.ConceptID) {
		owned := r.termOwned
		if why := r.allowRootLaunch(ctx, res, res.ConceptID); why != "" {
			return r.fail(ctx, why)
		}
		if !owned && r.termOwned {
			r.closeVisibleTerminal(ctx)
		}
	}
	plans := r.s.Plans(res.ActionID, actOn)
	if len(plans) == 0 {
		// The concept space has no way: ask outside for the missing
		// knowledge, then look again.
		r.event("judge", res.ConceptID, "", "no way is known; asking outside for one")
		r.askOutside(ctx, res, actOn)
		plans = r.s.Plans(res.ActionID, actOn)
	}
	ep.Plans = plans
	if len(plans) == 0 {
		if res.ActionID == "act.set" {
			if v, ok := res.Params["value"].(string); ok {
				if c, _ := r.s.graph.Get(v); ok {
					return r.fail(ctx, fmt.Sprintf("the request is understood — give the %s the %s %s — but the concept space knows no way to set a property yet (it would be done through the desktop's settings; teach that sequence when skills can be learned)", res.ConceptName, res.Params["property"], c.Name))
				}
			}
		}
		return r.fail(ctx, fmt.Sprintf("the concept space knows no way to %s", goal))
	}
	for i, p := range plans {
		r.event("plan", res.ConceptID, "", fmt.Sprintf("way %d/%d: %s", i+1, len(plans), r.describePlan(p)))
	}

	r.setPhase(PhaseObserve)
	// A first full observation: what exists on screen decides which ways can
	// be used (a way needing a terminal needs a terminal on screen).
	obs0 := r.observe(ctx, true)
	if obs0 == nil && ctx.Err() != nil {
		return r.cancel(ctx)
	}
	// A message from the user while the task runs steers it.
	if done, err := r.steerByAssist(ctx); done {
		return err
	}
	r.dismissSessionDialog(ctx)
	// A browser tab that crashed shows its crash page ("Gah. Your tab just
	// crashed.") with a Restore This Tab button: a person restores it before
	// going on, and so does the engine.
	r.recoverCrashedTab(ctx, obs0)
	// A program that crashed after an earlier task left its crash reporter on
	// screen (GIMP's "GIMP Crash Debug" saying it crashed with a fatal error):
	// it is closed the way a person does — its Close button, never Restart or
	// Send report — before anything is tried. Left to stand, the dialog guard
	// (which trusts no dialog the task did not open) stops every way behind
	// it: the next request would fail for a dialog it has nothing to do with.
	if r.dismissStrayCrashReporters(ctx, obs0) {
		if obs := r.observe(ctx, false); obs == nil && ctx.Err() != nil {
			return r.cancel(ctx)
		}
	}
	// Backward-chain from target goal to current observed state: rank plans by
	// expected utility (probability / approx cost + risk, accounting for what
	// is already on screen and which commands are installed locally).
	if goalPlans := r.s.BackwardPlan(res, r.onScreen, r.activeDE()); len(goalPlans) > 0 {
		ranked := make([]Plan, 0, len(goalPlans))
		for _, gp := range goalPlans {
			ranked = append(ranked, gp.Primary)
		}
		plans = r.humanObserverOrder(ranked, res)
		ep.Plans = plans
		top := goalPlans[0]
		r.event("plan", res.ConceptID, "planner.backward",
			fmt.Sprintf("best path (%d step(s), p=%.2f, ~%.1fs, utility=%.2f): %s",
				len(top.Steps), top.TotalP, top.TotalCost, top.Utility, r.describePlan(top.Primary)))
	}
	// What the ways need on screen is brought there first: a folder is made
	// inside the file manager, so with no file manager on screen it is opened
	// (by the program's own command, the way that needs nothing on screen).
	if r.openRequirements(ctx, plans, res, actOn) {
		if obs := r.observe(ctx, true); obs == nil && ctx.Err() != nil {
			return r.cancel(ctx)
		}
	}
	// A described look is on screen when the look prober finds it: the
	// planner reads the frame's evidence to know what can be acted on, so the
	// look is run on the frame it will read ("click the little blue
	// rectangle" is about a thing that is right there).
	if h := r.s.VisualHints(); h != nil && len(h.Colors) > 0 && actOn != "" {
		if lf := r.s.LatestFrame(); lf != nil {
			_ = r.s.ensureEvidence(ctx, lf, actOn, 0)
		}
	}
	// No way can run now (what it needs is not on screen, the program is not
	// installed): the path from the current state to one where the goal is
	// executable is planned from both ends and walked step by step — "open
	// firefox" on a computer without it becomes "install firefox, open
	// firefox"; typing into a terminal with none open opens one first.
	facts := r.planFacts(r.s.LatestFrame())
	// A goal that removes something never plans to produce its target: opening
	// the window one asked to close would create the very thing the request
	// wants gone. If it is not there, the ways below say so plainly.
	if _, missing := r.goalExecutable(res, facts); (missing != "" || len(r.usablePlans(plans, res, actOn)) == 0) && !removingGoal(res.ActionID) {
		if path := r.planPath(res, facts); len(path) > 0 {
			var reqs []string
			for _, st := range path {
				reqs = append(reqs, st.request)
			}
			r.event("plan", res.ConceptID, "planner.bidir", fmt.Sprintf("current state lacks what %s needs; path to the desired state: %s → %s", goal, strings.Join(reqs, ", "), goal))
			cr := &chainReporter{Reporter: r.deps.Reporter}
			rd := r.deps
			rd.Reporter = cr
			// The look context of this request belongs to this episode: a
			// step run on the way clears the space's task hints when it
			// finishes, so they are put back after each step.
			savedHints := r.s.VisualHints()
			savedTarget := r.s.LookTarget()
			savedScopeKind, savedScopeWin := r.s.LookScope()
			restoreLook := func() {
				r.s.SetVisualHints(savedHints)
				r.s.SetLookTarget(savedTarget)
				r.s.SetLookScope(savedScopeKind, savedScopeWin)
			}
			for i, st := range path {
				if ctx.Err() != nil {
					return r.cancel(ctx)
				}
				r.subtask(2, fmt.Sprintf("Path step %d of %d: %s (%s)", i+1, len(path), st.request, st.why), true, nil)
				nr := NewRunner(rd)
				nr.deps.Request, nr.deps.Context = st.request, st.request
				err := nr.Run(ctx)
				restoreLook()
				if err != nil {
					return r.fail(ctx, fmt.Sprintf("%s needs %s first, and that step did not succeed: %v", goal, st.request, err))
				}
				if nep := nr.Episode(); nep != nil && nep.Outcome != "" && nep.Outcome != executionengine.StatusCompleted {
					return r.fail(ctx, fmt.Sprintf("%s needs %s first, and that step did not succeed: %s", goal, st.request, nep.Summary))
				}
				sleepCtx(ctx, 300*time.Millisecond)
			}
			if obs := r.observe(ctx, true); obs == nil && ctx.Err() != nil {
				return r.cancel(ctx)
			}
			// A terminal-hosted program (vim, neovim, nano, htop) the path
			// just installed is opened now: in a terminal, confirmed by its
			// screen there.
			if did, err := r.terminalProgramStep(ctx, res); did {
				return err
			}
			plans = r.usablePlans(r.s.Plans(res.ActionID, actOn), res, actOn)
			if len(plans) == 0 {
				return r.fail(ctx, fmt.Sprintf("%s: the path (%s) was walked but the goal is still not reachable: %s", goal, strings.Join(reqs, ", "), strings.Join(r.taskableNames()[:min(4, len(r.taskableNames()))], ", ")))
			}
		}
	}
	// The engine does not give up after one pass: the ways are tried in
	// order, and when none worked the screen is put back in order and they
	// are tried again (a second look reads what the first missed), for up
	// to the task's time budget.
	var deadline time.Time
	if r.deps.MaxTime > 0 {
		deadline = time.Now().Add(r.deps.MaxTime)
	}
	timedOut := func() bool { return !deadline.IsZero() && time.Now().After(deadline) }
	var notes []string
	wayFails := map[string]int{}
	for round := 0; round < 4 && !timedOut(); round++ {
		if round > 0 {
			if ctx.Err() != nil {
				return r.cancel(ctx)
			}
			r.event("explore", res.ConceptID, "", fmt.Sprintf("round %d: nothing worked once; the screen is put back in order and the ways are tried again", round+1))
			r.resetScreen(ctx)
			r.failed, r.produced, r.reached, r.bestReason = nil, map[string]bool{}, map[string]bool{}, ""
			r.selectorMiss = ""
			r.bestPost = 0
			notes = nil
			r.subtask(2, fmt.Sprintf("Try again (round %d): observe screen and recognize %s", round+1, res.ConceptName), true, nil)
			obsR := r.observe(ctx, true)
			if obsR == nil && ctx.Err() != nil {
				return r.cancel(ctx)
			}
			// The screen is put back in order: a browser tab may have crashed
			// meanwhile, and is restored before the ways are tried again.
			r.recoverCrashedTab(ctx, obsR)
			if !r.unlockIfLocked(ctx) {
				return r.fail(ctx, "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked")
			}
		}
		attempt := 0
		dropped := 0
		usable := r.usablePlans(plans, res, actOn)
		for pi, plan := range usable {
			if ctx.Err() != nil {
				return r.cancel(ctx)
			}
			// The supervisor: a way that failed twice is not tried a third
			// time — nothing new would come of it.
			if wayFails[plan.EdgeID+"|"+r.describePlan(plan)] >= 2 {
				r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s dropped: it failed twice", r.describePlan(plan)))
				dropped++
				continue
			}
			// A message from the user while the task runs steers it.
			if done, err := r.steerByAssist(ctx); done {
				return err
			}
			if timedOut() {
				break
			}
			// Never right-click on top of an open context menu: that closes
			// the menu it opened (the engine's own open-close loop). The menu
			// is closed and this way is given up; the next way is tried.
			if plan.Primitive == "act.right-click" && r.onScreen(CMenu) {
				r.event("judge", res.ConceptID, "", "a context menu is already open: right-clicking again would close it; the menu is closed and this way given up")
				r.closeAfter(ctx, Plan{Target: CMenu})
				wayFails[plan.EdgeID+"|"+r.describePlan(plan)] += 2
				continue
			}
			r.event("plan", res.ConceptID, "", fmt.Sprintf("try way %d/%d: %s", pi+1, len(usable), r.describePlan(plan)))
			// A menu an earlier way opened is closed before a way that does
			// not use it: left open, it covers what the next way produces.
			if pi > 0 && r.onScreen(CMenu) && !r.s.graph.IsA(plan.Target, CMenu) && plan.Target != "desktop.menu-entry" {
				r.closeAfter(ctx, Plan{Target: CMenu})
			}
			cmds := r.commandsFor(res, plan)
			if plan.Primitive == "act.run" && len(cmds) == 0 {
				r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: no command is known for it", r.describePlan(plan)))
				continue
			}
			tries := 2 // up to two instances per way…
			if plan.Primitive == "act.run" {
				tries = max(2, len(cmds)) // …or one try per known command
			}
			interruptedTries := 0
			for n := 0; n < tries; n++ {
				if timedOut() {
					break
				}
				var inst, rep *Instance
				attempt++
				if plan.Primitive == "act.run" && n < len(cmds) {
					planTry := plan
					planTry.Params = map[string]any{}
					for k, v := range plan.Params {
						planTry.Params[k] = v
					}
					planTry.Params["cmd"] = cmds[n]
					plan = planTry
				}
				if plan.Via != "" && attempt == 1 {
					if kc, ok := r.s.graph.Get(plan.Via); ok {
						r.event("generalize", res.ConceptID, "", fmt.Sprintf("no way of its own to %s the %s: it is a %s, so the %s's way is used (%s)", plan.Goal[4:], res.ConceptName, kc.Name, kc.Name, r.describePlan(plan)))
					}
				}
				r.subtask(2, fmt.Sprintf("Observe screen and recognize %s (way %d/%d, try %d)", res.ConceptName, pi+1, len(plans), attempt), true, nil)
				if plan.Target != "" && !plan.Part && plan.Primitive != "act.run" {
					// The way acts on something that stands for the target and is
					// not a part of it: an icon or launcher known to be it, a menu
					// in which it is listed by name. When none is on screen, the
					// graph tells what produces it.
					inst, rep = r.recognizeRepresentative(ctx, res, plan)
					if inst == nil {
						// The thing the way acts on is on screen in its own right
						// (the browser's address bar for a site, though the site
						// is not shown yet): it is used where it is.
						if direct := r.recognize(ctx, plan.Target); direct != nil {
							inst = direct
							name := plan.Target
							if c, ok := r.s.graph.Get(plan.Target); ok && c.Name != "" {
								name = c.Name
							}
							r.event("recognize", plan.Target, "", fmt.Sprintf("the way acts on the %s on screen, for the %s", name, res.ConceptName))
						}
					}
					if inst == nil && !r.reached[plan.Target] {
						r.reached[plan.Target] = true
						if r.produce(ctx, res, plan) {
							n-- // what the way needs was brought on screen: look once more
							continue
						}
					}
					if inst == nil {
						why := r.unknownRepresentative(ctx, res, plan)
						if r.selectorMiss != "" {
							// The words of the request matched nothing on the page: that
							// is the answer, not which representatives were looked at.
							why = []string{r.selectorMiss}
						}
						notes = append(notes, why...)
						r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: %s", r.describePlan(plan), strings.Join(why, "; ")))
						break
					}
				} else {
					inst = r.recognize(ctx, actOn)
					if inst == nil && plan.Target != "" && plan.Primitive == "act.run" {
						// The way runs a command where the desktop runs commands:
						// that place (its run dialog) is what is acted on.
						inst = r.recognize(ctx, plan.Target)
						if inst == nil && !r.reached[plan.Target] {
							r.reached[plan.Target] = true
							if r.produce(ctx, res, plan) {
								n--
								continue
							}
						}
						if inst == nil {
							notes = append(notes, fmt.Sprintf("no %s could be opened to run a command", shortName(plan.Target)))
							break
						}
					}
				}
				if inst != nil && plan.Part && plan.Target != "" {
					// A way that acts on a part of the target (its close button)
					// needs the instance that has that part: a program's window,
					// not the icon that stands for it.
					if withPart := r.instanceWithPart(ctx, actOn, plan); withPart != nil {
						inst = withPart
					}
				}
				if inst != nil && plan.Primitive == "act.run" && plan.Target != "" {
					// the run dialog is acted on, not the program
				} else if inst != nil && (plan.Primitive == "act.key" || plan.Primitive == "act.type") && !r.s.graph.IsA(actOn, "desktop.window") && r.s.graph.HasPartTo(actOn, "desktop.window") {
					// Keys go to whatever has focus: a program that is not itself
					// a window can only receive them through its window, so a
					// keyboard way needs that window on screen.
					windowPlan := plan
					windowPlan.Target, windowPlan.Scope = "", "desktop.window"
					if withPart := r.instanceWithPart(ctx, actOn, windowPlan); withPart == nil {
						r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: the %s has no window on screen to receive keys", r.describePlan(plan), res.ConceptName))
						notes = append(notes, fmt.Sprintf("no window of the %s on screen for %s", res.ConceptName, plan.Primitive[4:]))
						break
					} else {
						inst = withPart
					}
				}
				if inst != nil && plan.Primitive != "act.run" && plan.Scope != "" && !r.s.graph.IsA(actOn, plan.Scope) && r.s.graph.HasPartTo(actOn, plan.Scope) {
					// The way is written for a part of the target (a program's
					// window) and reached through composition: it can only be
					// done while that part exists. Acting on the icon instead
					// would send a window's keystroke to whatever has focus.
					if withPart := r.instanceWithPart(ctx, actOn, plan); withPart == nil {
						if c, ok := r.s.graph.Get(plan.Scope); ok {
							notes = append(notes, fmt.Sprintf("no %s of the %s on screen, so it cannot be %sd that way", c.Name, res.ConceptName, plan.Goal[4:]))
						}
						r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: the %s has no %s on screen", r.describePlan(plan), res.ConceptName, shortName(plan.Scope)))
						break
					} else {
						inst = withPart
					}
				}
				if inst == nil && plan.Primitive == "act.run" && plan.Target == "" {
					// Running a command needs nothing on screen: the command is about
					// the concept (its name is what the program is called).
					screen := obsRectSize(r)
					inst = &Instance{ID: "concept", ConceptID: actOn, ConceptName: res.ConceptName, Rect: screen, Prior: 1, Posterior: 1, Identified: true, EvaluatedAt: time.Now()}
				}
				if inst == nil && len(r.failed) > 0 && res.ActionID == "act.close" && r.s.graph.IsA(actOn, "program") {
					// An earlier attempt in this episode acted on the program's
					// window and no window of it is left: the close took effect
					// even though its confirmation was missed (a slow frame under
					// load). Saying "no window on screen" then would be false.
					if f := r.observe(ctx, false); f != nil {
						left := 0
						for _, w := range x11WindowsOf(f) {
							if w.app() && r.windowNamesProgram(w, actOn) {
								left++
							}
						}
						if left == 0 {
							return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s closed (no window of it is on screen any more)", ep.Request, res.ConceptName))
						}
					}
				}
				if inst == nil {
					r.subtask(2, fmt.Sprintf("No instance of %s identified", res.ConceptName), false, nil)
					if r.selectorMiss != "" {
						notes = append(notes, r.selectorMiss)
					}
					if len(notes) == 0 {
						if r.s.graph.IsA(actOn, "program") && r.s.graph.HasPartTo(actOn, CWindow) {
							// A program is on screen through its window: with no
							// window there is nothing of it to see.
							notes = append(notes, fmt.Sprintf("no window of the %s on screen", res.ConceptName))
						} else {
							notes = append(notes, fmt.Sprintf("no instance of %q on screen (%s)", res.ConceptName, r.bestReason))
						}
					}
					break
				}
				r.rep = rep
				if plan.Primitive == "act.drag" {
					if r.recogRef != nil {
						inst = r.windowInstanceFor(r.recogRef, inst)
					}
					inst = r.restoreIfMaximized(ctx, res, inst)
				}
				ok, att := r.actAndVerify(ctx, res, plan, inst, attempt)
				r.rep = nil
				// The window manager's application windows after the action:
				// undo compares them with the ones before it to know what was
				// opened or closed (the attempt is copied into the episode, so
				// it is filled before it is appended).
				if f := r.s.LatestFrame(); f != nil {
					att.WindowsAfter = appWindowIDs(x11WindowsOf(f))
				}
				ep.Attempts = append(ep.Attempts, att)
				// Between actions the pointer waits on a quiet spot: over a button
				// or a workspace cell its pixels were in what the probers read.
				if !cursorExpectation(ep.Expectations) && hostPointer(r.raw) {
					r.parkCursor(ctx)
				}
				r.setPhase(PhaseLearn)
				r.subtask(5, "Learn from the outcome", true, nil)
				r.learn(inst, att)
				if err := r.s.Flush(); err != nil {
					logf("flush failed: %v", err)
				}
				r.subtask(5, fmt.Sprintf("Learned from %s outcome", att.Outcome), false, nil)
				if !ok && res.ActionID == "act.open" && r.s.graph.IsA(actOn, "program") && !r.s.graph.IsA(actOn, CWindow) {
					// The program was started but its confirmation was missed
					// (a cold start can outlast the verification window): a
					// window of it that was not there before the task is the
					// goal reached. Launching it again for every missed
					// confirmation would open one more instance each time (a
					// single "open calculator" left five windows on a desktop).
					if n := r.programWindowCountNow(ctx, actOn); n > r.openBaseline {
						r.learnPatterns(res, plan, inst, rep, ep.Expectations)
						if res.ConceptID != "display" {
							r.s.Memory().SetFact("last.opened", res.ConceptID, res.ConceptName, 0.95, "action", 0)
						}
						r.maximizeOpenedWindow(ctx, res)
						return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s, a window of the %s is on screen (%d open)", ep.Request, r.describePlan(plan), res.ConceptName, n))
					}
				}
				if ok {
					r.learnPatterns(res, plan, inst, rep, ep.Expectations)
					// The human-observer stage of a program's opening: the
					// window is made to fill the screen the way a person does
					// it — unless the request asked to leave it as it is.
					if res.ActionID == "act.open" {
						r.maximizeOpenedWindow(ctx, res)
					}
					// A downloaded file that is important (the operating
					// system's kernel) is checked before it is used: its
					// checksum and its publisher's signature.
					if res.ActionID == "act.download" {
						if f, ok := r.s.Memory().GetFact("last.downloaded"); ok {
							if p, _ := f.Value.(string); p != "" && r.needsVerification(p) {
								if verr := r.verifyDownloadedFile(ctx, p); verr != nil {
									return verr
								}
								if r.verifyNote != "" {
									return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s; %s", ep.Request, r.describePlan(plan), r.verifyNote))
								}
							}
						}
					}
					return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s, %s confirmed after %s", ep.Request, r.describePlan(plan), r.expectedName(), r.actualDur()))
				}
				if ctx.Err() != nil {
					return r.cancel(ctx)
				}
				if att.Outcome == "interrupted" && interruptedTries < 2 {
					// The screen changed under the way (a dialog appeared, a
					// prompt took the focus): the way is tried again against
					// the fresh state instead of being blamed for it.
					interruptedTries++
					r.event("recover", res.ConceptID, "", fmt.Sprintf("the screen changed under the way (%s): the screen is looked at again and the same way is retried", att.Note))
					n--
					continue
				}
				if att.Note != "" {
					notes = append(notes, att.Note)
				}
				wayFails[plan.EdgeID+"|"+r.describePlan(plan)]++
				logf("way %d attempt %d on %s failed: %s", pi+1, attempt, res.ConceptName, att.Note)
				if att.Outcome == "error" {
					break // nothing was done: the way itself is not usable, the instance is not at fault
				}
				// A key changes nothing about where the instance is: it stays a
				// valid target for the other ways. A pointer action that did not
				// work there makes the place suspect.
				if plan.Primitive != "act.key" && plan.Primitive != "act.type" {
					r.failed = append(r.failed, inst.Rect)
				} else {
					r.event("explore", inst.ConceptID, "", "the key did not do it; the place is still the thing's — the other ways are tried there")
				}
				// A menu or dialog the way opened is closed before the next way.
				r.closeAfter(ctx, plan)
				if plan.Primitive == "act.run" && n+1 < len(cmds) {
					// Say which command was really run (the request's color
					// or image filled in), not the template with {color}.
					shown := cmds[n]
					if filled, ferr := r.fillCommand(res, cmds[n]); ferr == nil {
						shown = filled
					}
					notes = append(notes, fmt.Sprintf("%s did not start anything", shown))
				}
			}
		}
		if dropped > 0 && dropped == len(usable) {
			// The supervisor: every way has failed twice — another round would
			// only repeat what is known not to work.
			r.event("judge", res.ConceptID, "", "every way has failed twice: stop here rather than repeat them")
			break
		}
		// Fast-fail if we tried to open a known program that has no installed
		// binary or .desktop entry on this machine (no point retrying 4 rounds).
		if round == 0 && res.ActionID == "act.open" && r.s.graph.IsA(actOn, "program") && !r.anyCommandInstalled(actOn) {
			msg := fmt.Sprintf("%s is not installed on this computer (no matching command or desktop entry found)", res.ConceptName)
			r.s.Memory().SetFact("installed:"+strings.ToLower(res.ConceptName), actOn, false, 1.0, "probe", 2*time.Minute)
			r.event("judge", actOn, "env.installed", msg)
			return r.fail(ctx, msg)
		}
	}
	if len(notes) == 0 {
		notes = append(notes, "no usable way")
	}
	if timedOut() {
		notes = append(notes, fmt.Sprintf("gave up after %s of trying", r.deps.MaxTime.Round(time.Second)))
	}
	return r.fail(ctx, fmt.Sprintf("%s did not succeed: %s", goal, strings.Join(uniqStrings(notes), "; ")))
}

// fillPlanCommand fills a command way's template for the request ("{browser}
// {url}", "{name}", "{color}"…) and keeps the filled command in the plan, so
// the way is described to the user to with the command it really runs
// ("open website by run a command (firefox https://freebsd.org)"), never
// with the template's placeholders.
func (r *Runner) fillPlanCommand(res *Resolution, plan *Plan) (string, error) {
	tmpl, _ := plan.Params["cmd"].(string)
	filled, err := r.fillCommand(res, tmpl)
	if err != nil {
		return "", err
	}
	if filled != "" && plan.Params != nil {
		plan.Params["cmd"] = filled
	}
	return filled, nil
}

// describePlan is the text form of a way: the goal, the primitive action
// that performs it and what it acts on, named as the graph names them.
func (r *Runner) describePlan(p Plan) string {
	name := func(id string) string {
		if c, ok := r.s.graph.Get(id); ok && c.Name != "" {
			return c.Name
		}
		return shortName(id)
	}
	if p.Goal == p.Primitive {
		text := name(p.Primitive)
		if dir, _ := p.Params["direction"].(string); dir != "" {
			text += " (" + dir
			if sp, _ := p.Params["speed"].(string); sp != "" {
				text += ", " + sp
			}
			text += ")"
		} else if sp, _ := p.Params["speed"].(string); sp != "" {
			text += " (" + sp + ")"
		}
		return text
	}
	text := fmt.Sprintf("%s by %s", name(p.Goal), name(p.Primitive))
	if p.Target != "" {
		text += " on " + name(p.Target)
	}
	if key, _ := p.Params["key"].(string); key != "" {
		text += " (key " + key + ")"
	}
	if cmd, _ := p.Params["cmd"].(string); cmd != "" {
		text += " (" + cmd + ")"
	}
	if p.Params["where"] == "outside" {
		text += " (outside)"
	}
	if dir, _ := p.Params["direction"].(string); dir != "" {
		text += " (" + dir
		if sp, _ := p.Params["speed"].(string); sp != "" {
			text += ", " + sp
		}
		text += ")"
	} else if sp, _ := p.Params["speed"].(string); sp != "" {
		text += " (" + sp + ")"
	}
	return text
}

// shortName strips a concept namespace: act.close → close.
func shortName(id string) string {
	if i := strings.LastIndex(id, "."); i >= 0 && i < len(id)-1 {
		return id[i+1:]
	}
	return id
}

func uniqStrings(in []string) []string {
	seen := map[string]bool{}
	var out []string
	for _, s := range in {
		if s == "" || seen[s] {
			continue
		}
		seen[s] = true
		out = append(out, s)
	}
	return out
}

// recognizeRepresentative finds the target concept on something that
// represents it (an icon or a launcher known to be the target).
func (r *Runner) recognizeRepresentative(ctx context.Context, res *Resolution, plan Plan) (*Instance, *Instance) {
	for i := 0; i < r.deps.RecognizeAttempts; i++ {
		obs := r.observe(ctx, true)
		if obs == nil {
			return nil, nil
		}
		pairs := r.s.Representatives(ctx, obs, res.ConceptID, plan.Target)
		// The representative whose pattern matched best is tried first.
		sort.SliceStable(pairs, func(i, j int) bool { return pairs[i].Target.Anchor.Conf > pairs[j].Target.Anchor.Conf })
		for _, pair := range pairs {
			if r.wasFailed(pair.Target.Rect) {
				continue
			}
			r.recogRef = obs
			r.ep.Instances = []*Instance{pair.Target}
			r.ep.Chain = pair.Target.Chain
			r.subtask(2, fmt.Sprintf("%s found on a %s at %s (way: %s)", res.ConceptName, pair.Representative.ConceptName, fmtRect(pair.Representative.Rect), r.describePlan(plan)), true, nil)
			return pair.Target, pair.Representative
		}
		if (plan.Target == "desktop.menu-entry" || plan.Target == "desktop.applications-menu" || r.s.graph.IsA(plan.Target, CMenu)) && r.openCategory(ctx, res) {
			i-- // a category of the menu was opened: its entries are read next
			continue
		}
		if i < r.deps.RecognizeAttempts-1 {
			select {
			case <-ctx.Done():
				return nil, nil
			case <-time.After(r.deps.RetryDelay):
			}
		}
	}
	return nil, nil
}

// unknownRepresentative explains, without guessing, why a representative
// way could not be used: which representatives were seen and that none is
// known to be the target. It also asks the user to show it once: while the
// request is pending the engine learns which representative is the target
// from the user's own action.
func (r *Runner) unknownRepresentative(ctx context.Context, res *Resolution, plan Plan) []string {
	if !r.s.hasPrototypeProber(res.ConceptID) {
		return []string{fmt.Sprintf("no %s on screen to act on", res.ConceptName)}
	}
	repName := plan.Target
	if c, ok := r.s.graph.Get(plan.Target); ok {
		repName = c.Name
	}
	// Candidates are everything the probers proposed for the representative
	// concept (dock items, icons), not only fully identified instances: a
	// launcher's identification is marginal and changes under the cursor.
	candidates := r.representativeRects(plan.Target)
	var windows []Rect
	for _, inst := range r.ep.OnScreen {
		if inst.Identified && inst.ConceptID == CWindow {
			windows = append(windows, inst.Rect)
		}
	}
	if len(candidates) == 0 {
		return []string{fmt.Sprintf("no %s on screen to act on", repName)}
	}
	return []string{fmt.Sprintf("none of the %d %s(s) on screen is known to be the %s", len(candidates), repName, res.ConceptName)}
}

// representativeRects lists the rects probers proposed for a concept on the
// latest frame (its own probers and those of the concepts it borrows).
func (r *Runner) representativeRects(conceptID string) []Rect {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	var out []Rect
	seen := map[Rect]bool{}
	add := func(rc Rect) {
		if rc.Area() > 0 && !seen[rc] {
			seen[rc] = true
			out = append(out, rc)
		}
	}
	for _, cid := range append([]string{conceptID}, r.s.graph.AnchorConcepts(conceptID)...) {
		for _, e := range obs.Evidence(cid) {
			if e.Conf >= 0.3 {
				add(e.Rect)
			}
		}
	}
	return out
}

func (r *Runner) hasPrototypeProber(conceptID string) bool { return r.s.hasPrototypeProber(conceptID) }

// learnPatterns stores what a success taught: the pixel pattern of the
// representative that stood for the target and of the result it produced.
// learnPatterns keeps what a success showed: the pixel pattern of the thing
// that was acted on (a button, an icon) and of the result it produced (the
// program's window), so both are found again later. This is memory, not
// training: nothing is adjusted when a task fails.
func (r *Runner) learnPatterns(res *Resolution, plan Plan, inst, rep *Instance, exps []*ExpectationState) {
	if r.recogRef == nil {
		return
	}
	px := &Pixels{obs: r.recogRef, prober: "pixel.prototype"}
	target := inst
	if rep != nil {
		target = rep
	}
	owner := res.ActOn
	if !r.s.hasPrototypeProber(owner) {
		owner = res.ConceptID
	}
	if r.s.hasPrototypeProber(owner) && target.Anchor != nil {
		if cr, ok := rectFromDetails(target.Anchor.Details); ok && cr.Area() > 0 {
			if added, err := r.s.CapturePrototype(owner, px, cr); err == nil && added {
				r.event("learn", owner, "pixel.prototype", fmt.Sprintf("pattern of the %s captured (%s)", target.ConceptName, res.ConceptName))
			}
		}
	}
	// The result (the program's window) is how the target is found later.
	if r.s.hasPrototypeProber(res.ConceptID) {
		if f := r.s.LatestFrame(); f != nil {
			pxf := &Pixels{obs: f, prober: "pixel.prototype"}
			for _, e := range exps {
				if e.Status == "met" && !e.Gone && e.Rect.Area() >= 8000 {
					if added, err := r.s.CapturePrototype(res.ConceptID, pxf, e.Rect); err == nil && added {
						r.event("learn", res.ConceptID, "pixel.prototype", fmt.Sprintf("pattern of the resulting %s captured for %s", e.ConceptName, res.ConceptName))
					}
				}
			}
		}
	}
}

// usablePlans filters the ways that can be tried now: a way that needs a
// concept on screen is dropped (with an event) while that concept is absent,
// and so is a way that needs knowledge the engine does not have (a command).
// openRequirements opens what the ways need and what is not on screen: for
// every requirement that the concept space knows a program command for, the
// program is started and looked for. It reports whether anything was opened.
func (r *Runner) openRequirements(ctx context.Context, plans []Plan, res *Resolution, actOn string) bool {
	opened, tried := false, map[string]bool{}
	for _, p := range plans {
		req := p.Requires
		if req == "" || tried[req] || req == res.ConceptID || req == actOn || r.onScreen(req) || len(r.s.Plans("act.open", req)) == 0 {
			continue
		}
		tried[req] = true
		c, ok := r.s.graph.Get(req)
		if !ok {
			continue
		}
		cands := r.commandsFor(&Resolution{ConceptID: req, ActOn: req, ActionID: "act.open", ConceptName: c.Name}, Plan{Command: true})
		if len(cands) == 0 {
			continue
		}
		r.event("plan", res.ConceptID, "", fmt.Sprintf("%s is needed first and not on screen: starting it (%s)", c.Name, cands[0]))
		r.subtask(2, fmt.Sprintf("Open the %s (needed to %s)", strings.ToLower(c.Name), res.ActionName), true, nil)
		if r.deps.Actuator == nil {
			return false
		}
		if err := r.deps.Actuator.Run(ctx, cands[0]); err != nil {
			r.event("plan", req, "", fmt.Sprintf("could not start %s: %v", c.Name, err))
			continue
		}
		for i := 0; i < 6 && !r.onScreen(req); i++ { // a program takes a moment to show its window
			sleepCtx(ctx, 500*time.Millisecond)
			if ctx.Err() != nil {
				return opened
			}
			r.observe(ctx, false)
		}
		if r.onScreen(req) {
			opened = true
			r.event("met", req, "", fmt.Sprintf("the %s is on screen now", strings.ToLower(c.Name)))
		}
	}
	return opened
}

// humanObserverOrder is the human-observer filter on the ways to a goal: a
// way that names the thing a person would use (the browser's address bar for
// a site, the link on the page for a download) comes before the generic
// "act on the thing itself" fallback (a bare click), which is a guess; a
// request that asked to work behind the scenes keeps the plain order.
func (r *Runner) humanObserverOrder(plans []Plan, res *Resolution) []Plan {
	if r.deps.BehindTheScenes || len(plans) < 2 {
		return plans
	}
	// Opening a program by its own command is the way the engine knows works
	// on every desktop (the menu and launcher ways depend on what is
	// installed and shown); for everything else a command run on the host in
	// the background is the last resort: a way that acts on what is on screen
	// (the browser's address bar for a site, the link on the page) comes first.
	program := res != nil && r.s.graph.IsA(res.ActOn, "program")
	rank := func(p Plan) int {
		hostCmd := p.Command && p.Params["host"] == true
		generic := p.Scope == "" && p.Target == ""
		switch {
		case hostCmd && !program:
			return 2
		case generic:
			return 1
		default:
			return 0
		}
	}
	out := append([]Plan(nil), plans...)
	sort.SliceStable(out, func(i, j int) bool { return rank(out[i]) < rank(out[j]) })
	return out
}

func (r *Runner) usablePlans(all []Plan, res *Resolution, actOn string) []Plan {
	var out []Plan
	for _, p := range all {
		if p.Command && len(r.commandsFor(res, p)) == 0 {
			r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: no command for %s is known", r.describePlan(p), res.ConceptName))
			continue
		}
		if p.Requires != "" && !r.onScreen(p.Requires) && p.Requires != res.ConceptID && p.Requires != actOn {
			r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: needs %s on screen", r.describePlan(p), p.Requires))
			continue
		}
		out = append(out, p)
	}
	// A way that runs the program's own installed command needs nothing
	// found on screen first, so it leads over everything that still depends
	// on a menu, a launcher, an application finder or a dialog appearing —
	// it is the way that works the same on any desktop. When no command is
	// installed the ways that act on what is visible keep their order.
	isDirectCommand := func(p Plan) bool {
		if !p.Command || p.Target != "" {
			return false
		}
		for _, c := range r.commandsFor(res, p) {
			f := strings.Fields(c)
			if len(f) > 0 && !strings.HasPrefix(f[0], "{") && commandWorksCached(f[0]) {
				return true
			}
		}
		return false
	}
	// Giving the background (the desktop's surface) a color: the desktop's
	// own command sets it. A right-click on the desktop only opens its
	// context menu — "Change Background" / "Configure Desktop and
	// Wallpaper…" leads to a settings window where a person picks the color
	// — so the click itself never sets it, and a second right-click closes
	// the menu it opened (an open-close loop). That way is left out when the
	// command way is there.
	if res != nil && res.ActionID == "act.set" && isColorSetting(res) && isBackgroundThing(r.s.graph, res.ConceptID) {
		hasCmd := false
		for _, p := range out {
			if p.Primitive == "act.run" && p.Command {
				hasCmd = true
				break
			}
		}
		if hasCmd {
			kept := out[:0]
			for _, p := range out {
				if p.Primitive == "act.right-click" {
					r.event("plan", res.ConceptID, "", fmt.Sprintf("way %s skipped: a right-click opens the desktop's menu, it does not set the color (the desktop's own command does)", r.describePlan(p)))
					continue
				}
				kept = append(kept, p)
			}
			out = kept
		}
	}
	var direct, rest []Plan
	for _, p := range out {
		if isDirectCommand(p) {
			direct = append(direct, p)
		} else {
			rest = append(rest, p)
		}
	}
	out = append(direct, rest...)
	return out
}

// isColorSetting reports whether a resolution sets a color on something: a
// named color concept or "random" (a color picked when the command runs).
func isColorSetting(res *Resolution) bool {
	if res == nil {
		return false
	}
	if p, _ := res.Params["property"].(string); p == "color" {
		return true
	}
	v, _ := res.Params["value"].(string)
	return v == "random" || strings.HasPrefix(v, "color.")
}

// isBackgroundThing reports whether a concept is the desktop's background
// (the wallpaper surface, or the desktop itself).
func isBackgroundThing(g *Graph, id string) bool {
	for _, cid := range append([]string{id}, g.Lineage(id)...) {
		switch cid {
		case "background", "desktop.wallpaper":
			return true
		}
	}
	return false
}

// ObserveOnce performs a single full observation (used by the debug endpoint).
func (r *Runner) ObserveOnce(ctx context.Context, conceptID string) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		return fmt.Errorf("capture failed")
	}
	if conceptID != "" {
		r.evaluateTarget(obs, conceptID)
	}
	r.emit(true)
	return nil
}

// resolve maps the request to a concept and action, locally first.
func (r *Runner) resolve(ctx context.Context) *Resolution {
	obs := r.s.LatestFrame()
	// The site a browser open now shows (its address bar's text): the current
	// context a request about the page is read in ("download latest stable
	// kernel" on kernel.org, "press on the orange button amd64" on freebsd.org).
	if obs == nil {
		obs = r.observe(ctx, false) // nothing looked at yet in this process
	}
	site := r.siteOnScreen(ctx, obs)
	// Freshness: the newest frame may be the last look of the task before —
	// covered by the engine's own answer box or highlight box, or taken
	// before a page loaded. A browser is on screen: look at it as it is now.
	if site == "" && obs != nil && len(r.browserWindows(obs)) > 0 {
		if fresh := r.observe(ctx, true); fresh != nil {
			obs = fresh
			site = r.siteOnScreen(ctx, obs)
		}
	}
	res := ResolveLocalCtx(r.s.graph, r.deps.Request, ResolveContext{
		Whole:      r.deps.Context,
		Site:       site,
		InTerminal: r.deps.PreferTerminal,
		OnScreen: func(id string) bool {
			if obs == nil {
				return false
			}
			// A program is on screen when its window is: its name read in the
			// text of a web page ("click on VLC media player" over a search
			// results page) is page content, not the program.
			if r.s.graph.IsA(id, "program") && !programWindowOnScreen(r.s.graph, obs, id) {
				return false
			}
			return len(obs.Evidence(id)) > 0
		},
		History: func(id string) float64 {
			n := 0.0
			for _, act := range []string{"act.open", "act.click", "act.close"} {
				if f, ok := r.s.Memory().GetFact("verdict:" + id + ":" + act); ok {
					if m, ok := f.Value.(map[string]any); ok {
						if v, ok := m["approved"].(float64); ok {
							n += v
						}
					}
				}
			}
			return n
		},
	})
	if res != nil {
		res.By = "local"
		r.event("resolve", res.ConceptID, "", "local tokenizer: "+strings.Join(res.Tokens, " "))
		r.emit(true)
		return res
	}
	// A question the local tokenizer could not map to an action (what are my
	// goals, what was I doing, what does the clock show) is still a question:
	// it is answered from memory or by looking, never sent to a model to pick
	// an action from.
	if q := parseQuestion(r.deps.Request, "", ""); q != nil {
		return &Resolution{ConceptID: "display", ConceptName: "display", ActionID: "act.ask", ActionName: "ask", Confidence: 0.6, Params: map[string]any{}, Question: q, By: "local"}
	}
	if r.deps.LLM == nil || !r.s.LLMAllowed() {
		return nil
	}
	r.ep.LLMRequests++
	if r.deps.LLMRequests != nil {
		r.deps.LLMRequests(1)
	}
	llmCtx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	res = ResolveWithLLMContext(llmCtx, r.deps.LLM, r.deps.Provider, r.deps.Model, r.deps.Thinking, r.s.graph, r.deps.Request, r.s.Memory().SemanticContext(6))
	if res != nil {
		res.By = "llm"
		if res.Semantics == nil {
			res.Semantics = semanticsForResolution(r.s.graph, r.deps.Request, res)
		}
	} else if llmCtx.Err() != nil {
		r.s.RecordLLMFailure(llmCtx.Err())
	}
	return res
}

// siteOnScreen reads the site a browser's address bar shows on an observation,
// walking back a few frames when the newest one carries no reading: the last
// task's answer box or highlight box can lie over the address bar, and the
// site a moment ago is still the site the browser shows.
func (r *Runner) siteOnScreen(ctx context.Context, obs *Observation) string {
	read := func(o *Observation) string {
		if o == nil {
			return ""
		}
		_ = r.s.ensureEvidence(ctx, o, "web.site", 0)
		for _, e := range o.Evidence("web.site") {
			if v := e.DetailString("site"); v != "" {
				return v
			}
		}
		return ""
	}
	if obs == nil {
		return ""
	}
	if s := read(obs); s != "" {
		return s
	}
	for i := int64(1); i <= 8; i++ {
		if f := r.s.Frame(obs.ID - i); f != nil {
			if s := read(f); s != "" {
				return s
			}
		}
	}
	return ""
}

// taskableNames lists the concepts a request can target.
func (r *Runner) taskableNames() []string {
	var out []string
	for _, c := range r.s.graph.Concepts() {
		if c.Taskable {
			out = append(out, c.Name)
		}
	}
	return out
}

// observe captures a frame and, on full observations, evaluates every
// salient concept so the UI shows what currently exists on the screen.
// observe captures a frame. Light observations (verification polls) may reuse
// the sentinel's frame, but only one captured after notBefore: a frame from
// before the action would show the world the action was meant to change.
func (r *Runner) observe(ctx context.Context, full bool, notBefore ...time.Time) *Observation {
	if r.deps.Capture == nil || ctx.Err() != nil {
		return nil
	}
	t0 := time.Now()
	var img image.Image
	var err error
	if !full {
		// A sentinel frame is reused only if it is newer than everything
		// seen so far in this episode: polling the same frame twice would
		// keep showing the world before the action.
		if f := r.s.SentinelFrame(); f != nil && (len(notBefore) == 0 || f.At.After(notBefore[0])) && f.At.After(r.lastLightAt) && time.Since(f.At) < 2*time.Second {
			img = f.Img // the sentinel already captured the screen moments ago
		}
	}
	r.lastLightAt = time.Now()
	if img == nil {
		if r.deps.Capture == nil {
			return nil
		}
		img, err = r.deps.Capture(ctx)
		if err != nil {
			logf("capture failed: %v", err)
			return nil
		}
	}
	latency := time.Since(t0)
	windows := ""
	if r.deps.Windows != nil {
		var w string
		var err error
		for try := 0; try < 3; try++ { // the X connection may not be up yet
			w, err = r.deps.Windows(ctx)
			if err == nil && w != "" {
				break
			}
			time.Sleep(50 * time.Millisecond)
		}
		if err == nil {
			windows = w
		} else {
			logf("x11 windows unavailable: %v", err)
		}
	}
	var cur image.Point
	hasCursor := false
	if r.deps.Cursor != nil {
		cur, hasCursor = r.deps.Cursor()
	}
	obs := r.s.NewObservation(img, windows, cur, hasCursor, latency)
	obs.HostX11 = r.hostX11 // only the host's window list may fall back to the X tree for windows it cannot describe
	obs.ReadText = full     // text is read on full observations, not on every verification poll
	if !full && r.recogRef != nil {
		obs.DiffRef = r.recogRef // verify against the frame before the action
	}
	if env := fmt.Sprintf("%dx%d", obs.W, obs.H); r.s.Env() != env {
		if err := r.s.SetEnv(env); err != nil {
			logf("set env failed: %v", err)
		}
	}
	if full {
		r.evaluateSalient(obs)
		// Layer understanding is published once per full frame: annotations
		// on existing evidence (occlusion, visible fragments, split layers,
		// window-menu coverage, tab switches) plus layer evidence for the
		// concept graph and the debug overlay.
		obs.RefreshLayers(r.s)
	}
	r.ep.Frame = infoOf(obs)
	r.event("observe", "", "", fmt.Sprintf("frame %d: %s, entropy %.3f, %d px probed (%.2f%%)", obs.ID, latency.Round(time.Millisecond), obs.Entropy(), obs.PixelsProbed(), 100*float64(obs.PixelsProbed())/float64(max(1, obs.W*obs.H))))
	r.emit(false)
	return obs
}

// evaluateSalient evaluates every salient concept on the observation — unless
// the screen did not change since the last full observation: identified
// concepts persist through time and are only revalidated when the sentinel
// reports an entropy spike (something actually changed).
func (r *Runner) evaluateSalient(obs *Observation) {
	entropy := obs.Entropy()
	// Something changed when the samples moved (entropy) or when the colors
	// of the screen changed their distribution (a recolored background, a
	// window taking focus) — the latter keeps the structure and is not
	// entropy.
	spike := entropy >= r.s.config.EntropySpike || obs.ColorShift >= 0.08
	if !spike && len(r.ep.OnScreen) > 0 {
		if len(r.seen) == 0 {
			r.seen = r.ep.OnScreen
		}
		for _, inst := range append(append([]*Instance{}, r.seen...), r.ep.Instances...) {
			inst.LastSeen = obs.At
			inst.Confirmations++
			inst.Posterior = round(inst.Posterior*math.Pow(0.995, float64(obs.At.Sub(inst.FirstSeen))/float64(time.Second)), 3)
		}
		// What the environment is (probed, not seen in pixels) is re-read:
		// the X connection may not have answered on the first frame.
		var kept []*Instance
		var seen []*Instance
		pixelSeen := func(inst *Instance) bool {
			c, ok := r.s.graph.Get(inst.ConceptID)
			return ok && c.Kind != KindEnv && !r.envProbed(c)
		}
		for _, inst := range r.ep.OnScreen {
			if pixelSeen(inst) {
				kept = append(kept, inst)
			}
		}
		for _, inst := range r.seen {
			if pixelSeen(inst) {
				seen = append(seen, inst)
			}
		}
		for _, c := range r.s.graph.Concepts() {
			if !c.Salient || c.Hidden || !r.envProbed(c) {
				continue
			}
			for _, inst := range r.s.NewEvaluator(obs).Evaluate(context.Background(), c.ID, r.s.config.MaxAnchors) {
				if inst.Identified {
					inst.FirstSeen, inst.LastSeen, inst.Confirmations = obs.At, obs.At, 1
					kept = append(kept, inst)
					seen = append(seen, inst)
				}
			}
		}
		sort.SliceStable(kept, func(i, j int) bool { return kept[i].Posterior > kept[j].Posterior })
		sort.SliceStable(seen, func(i, j int) bool { return seen[i].Posterior > seen[j].Posterior })
		r.ep.OnScreen = kept
		r.seen = seen
		r.s.SetSeenOnScreen(kept)
		// Working memory follows what is on screen even when nothing moved:
		// last-seen times stay fresh and anything no longer identified is
		// marked gone, so a later task does not act on a stale "present".
		r.s.Memory().SyncObservation(obs.At, seen, r.s.graph)
		// A panel and an open menu (concepts the window manager also lists)
		// keep their pixel evidence on the frame too: the work area, tiling,
		// the panel's parts and the menu entries are read from it without
		// evaluating the concept. Their probers are cheap; what a stable frame
		// skips is the letter reader, the window probers and the workspace
		// switcher (reached only through evaluating parts).
		for _, id := range []string{CPanel, CMenu, "de.lock-screen"} {
			c, ok := r.s.graph.Get(id)
			if !ok || c.Hidden || r.envProbed(c) || !r.hasEnvProber(c) {
				continue
			}
			_ = r.s.ensureEvidence(context.Background(), obs, id, 0)
		}
		r.event("persist", "", "", fmt.Sprintf("entropy %.3f below spike %.3f: %d active concepts kept", entropy, r.s.config.EntropySpike, len(r.ep.OnScreen)))
		return
	}
	// Every label of a full look is read before anything is evaluated: the
	// reading used to be lazy (a label was read when some concept asked for
	// it), so a frame's digits were read or not by chance of what asked.
	// Only on a frame that changed: a stable frame is not re-read (the
	// letters are the most expensive prober and its answers cannot change).
	if obs.ReadText {
		debugDigits = os.Getenv("TH_DEBUG_DIGITS") != ""
		// A browser page's text is read by the page text prober: find the
		// page's own bounds first (the browser chrome prober) so the letter
		// reader skips the page's labels — reading a text-heavy page's
		// paragraphs line by line a second time took tens of seconds a look.
		if len(r.browserWindows(obs)) > 0 {
			_ = r.s.ensureEvidence(context.Background(), obs, "web.page", 0)
			// The page's text — its links, buttons and rows — is read once
			// the page is known (a nested look while the browser chrome is
			// being read found no page evidence yet, so it is asked for
			// again here rather than depending on the order of evaluation).
			_ = r.s.ensureProber(context.Background(), obs, "pixel.page-text", "web.page.button", "web.page")
		}
		_ = r.s.ensureProber(context.Background(), obs, "pixel.letters", "desktop.label", "desktop.label")
		// The keys around the digits read, before anything is evaluated: a
		// key identified only after the on-screen list was built never shows.
		r.s.padKeysFromDigits(obs)
	}
	var onScreen []*Instance
	for _, c := range r.s.graph.Concepts() {
		if !c.Salient || c.Hidden || len(r.s.graph.AnchorConcepts(c.ID)) == 0 {
			continue
		}
		for _, inst := range r.s.NewEvaluator(obs).Evaluate(context.Background(), c.ID, r.s.config.MaxAnchors) {
			if inst.Identified {
				onScreen = append(onScreen, inst)
			}
		}
	}
	sort.SliceStable(onScreen, func(i, j int) bool { return onScreen[i].Posterior > onScreen[j].Posterior })
	// Everything identified is what working memory tracks. The on-screen
	// summary below is only what the UI shows, capped: tracking the summary
	// would mark every icon and label past the cap as gone on each frame
	// and bring it back on the next, so memory could not be trusted.
	r.seen = onScreen
	// The summary shows the main things on screen; text lines are capped so
	// they never push windows and buttons out of it.
	// The dock's launchers are "launcher" and "icon" at once: one label per
	// thing (the launcher names it; the icon under it is the same thing).
	onScreen = dedupeKinds(onScreen)
	onScreen = dropSameRect(onScreen, "desktop.icon", "desktop.launcher")
	onScreen = dropSameRect(onScreen, CPanelButton, CApplicationsButton)
	onScreen = dropSameRect(onScreen, CPanelButton, "desktop.launcher")
	onScreen = capKind(onScreen, "desktop.label", 4)
	onScreen = capKind(onScreen, "desktop.icon", 6)
	onScreen = capKind(onScreen, CPanelButton, 4)
	onScreen = capKind(onScreen, "desktop.launcher", 6)
	onScreen = capKind(onScreen, "desktop.panel", 3)
	onScreen = capKind(onScreen, "desktop.cursor", 1)
	onScreen = capKind(onScreen, "background", 1)
	// Every kind of thing gets a slot before any kind gets a second one: a
	// row of launchers must not push the workspace switcher or a calculator's
	// digit buttons out of the list.
	onScreen = oneOfEachKindFirst(onScreen)
	if len(onScreen) > 160 {
		onScreen = onScreen[:160]
	}
	// Environment statistics come from frames whose probers actually ran.
	r.s.ObserveEnv(obs)
	r.s.tuneFromX11(obs) // "not AGI": the desktop's own window list tunes the pixel detector
	// Instances seen before keep their identity and history.
	for _, inst := range r.seen {
		inst.FirstSeen = obs.At
		inst.LastSeen = obs.At
		inst.Confirmations = 1
		for _, prev := range r.ep.OnScreen {
			if prev.ConceptID == inst.ConceptID && prev.Rect.IoU(inst.Rect) >= 0.7 {
				inst.FirstSeen = prev.FirstSeen
				inst.Confirmations = prev.Confirmations + 1
			}
		}
	}
	r.ep.OnScreen = onScreen
	r.s.SetSeenOnScreen(onScreen)
	// Keys are the buttons around their digits (all probers have run now);
	// the digit buttons the letter reader did not read are placed by the
	// pad's layout from the ones it did.
	r.s.padKeysFromDigits(obs)
	r.s.inferPadDigits(obs)
	r.s.Memory().SyncObservation(obs.At, r.seen, r.s.graph)
	if spike {
		r.event("spike", "", "", fmt.Sprintf("entropy %.3f ≥ %.3f: concepts revalidated", entropy, r.s.config.EntropySpike))
	}
	if r.ep.Target != nil {
		r.evaluateTarget(obs, r.ep.Target.ConceptID)
	}
	// Keys are the buttons around their digits (all probers have run now);
	// the digit buttons the letter reader did not read are placed by the
	// pad's layout from the ones it did — on every full look, spike or not.
	r.s.padKeysFromDigits(obs)
	r.s.inferPadDigits(obs)
}

// dedupeKinds keeps one instance per concept per place (the same key seen
// on consecutive frames is one key, not three): the most posterior one.
func dedupeKinds(list []*Instance) []*Instance {
	out := make([]*Instance, 0, len(list))
	for _, inst := range list {
		dup := -1
		for i, o := range out {
			if o.ConceptID == inst.ConceptID && o.Rect.IoU(inst.Rect) >= 0.6 {
				dup = i
				break
			}
		}
		if dup < 0 {
			out = append(out, inst)
		} else if inst.Posterior > out[dup].Posterior || inst.Confirmations > out[dup].Confirmations {
			out[dup] = inst
		}
	}
	return out
}

// dropSameRect drops the instances of a concept that lie on the same thing
// as an instance of another (the dock's icon under its launcher): the other
// names the thing.
func dropSameRect(list []*Instance, drop, keep string) []*Instance {
	out := make([]*Instance, 0, len(list))
	for _, inst := range list {
		if inst.ConceptID == drop {
			same := false
			for _, k := range list {
				if k.ConceptID == keep && k.Rect.IoU(inst.Rect) >= 0.5 {
					same = true
					break
				}
			}
			if same {
				continue
			}
		}
		out = append(out, inst)
	}
	return out
}

// oneOfEachKindFirst orders instances by posterior but lets the best
// instance of every concept come before the second of any.
func oneOfEachKindFirst(list []*Instance) []*Instance {
	sorted := append([]*Instance(nil), list...)
	sort.SliceStable(sorted, func(i, j int) bool { return sorted[i].Posterior > sorted[j].Posterior })
	seenKind := map[string]int{}
	var first, rest []*Instance
	for _, inst := range sorted {
		seenKind[inst.ConceptID]++
		if seenKind[inst.ConceptID] == 1 {
			first = append(first, inst)
		} else {
			rest = append(rest, inst)
		}
	}
	return append(first, rest...)
}

// cursorExpectation reports whether an expectation is about the pointer's
// own place (a hover, a move, a tooltip under it): then the pointer stays
// where the action put it.
func cursorExpectation(exps []*ExpectationState) bool {
	for _, e := range exps {
		if e.ConceptID == "desktop.cursor" || e.Relation == "cursor-on-acted" || e.ConceptID == "desktop.tooltip" {
			return true
		}
	}
	return false
}

// envProbed reports whether a concept is recognized by probing the
// environment (its probers are of the env kind) rather than from pixels.
func (r *Runner) envProbed(c *Concept) bool {
	if c == nil || len(c.Probers) == 0 {
		return false
	}
	// A concept is probed from the environment only when everything that
	// recognizes it is the environment: a concept that also has pixel probers
	// (a panel, a program window) is still read from the screen and must not
	// force a pixel re-probe on every unchanged frame.
	for _, pid := range c.Probers {
		p := r.s.registry.Get(pid)
		if p == nil || p.Kind() != "env" {
			return false
		}
	}
	return true
}

// hasEnvProber reports whether any of a concept's probers reads the
// environment (the window manager's list) rather than pixels.
func (r *Runner) hasEnvProber(c *Concept) bool {
	if c == nil {
		return false
	}
	for _, pid := range c.Probers {
		if p := r.s.registry.Get(pid); p != nil && p.Kind() == "env" {
			return true
		}
	}
	return false
}

// evaluateTarget evaluates the target concept of the episode.
func (r *Runner) evaluateTarget(obs *Observation, conceptID string) {
	instances := r.s.NewEvaluator(obs).Evaluate(context.Background(), conceptID, r.s.config.MaxAnchors)
	if len(instances) > 6 {
		instances = instances[:6]
	}
	r.ep.Instances = instances
	if len(instances) > 0 {
		r.ep.Chain = instances[0].Chain
		if instances[0].Posterior > r.bestPost {
			r.bestPost = instances[0].Posterior
			r.bestChain = instances[0].Chain
			for _, item := range instances[0].Chain {
				if item.Status == StatusFailed {
					r.bestReason = fmt.Sprintf("best candidate failed %q (%s)", item.ConceptName, item.Note)
					break
				}
			}
			if r.bestReason == "" && !instances[0].Identified {
				r.bestReason = fmt.Sprintf("best candidate p=%.2f below threshold %.2f", instances[0].Posterior, r.s.config.IdentifyThreshold)
			}
		}
	}
}

// keptInstance is the instance of a concept identified on an earlier full
// look and kept through frames that did not change: its belief is read
// again from its evidence (the decay over time is for things that may have
// gone; on an unchanged screen they have not). Nothing when none was kept,
// or when the one kept was where an attempt failed.
func (r *Runner) keptInstance(conceptID string, obs *Observation) *Instance {
	var best *Instance
	for _, inst := range append(append([]*Instance{}, r.ep.OnScreen...), r.seen...) {
		if inst == nil || inst.ConceptID != conceptID || !inst.Identified || inst.Rejected || r.wasFailed(inst.Rect) || instanceMinimized(inst) {
			continue
		}
		if obs != nil && !obs.SamePixels && inst.Anchor != nil && inst.Anchor.DetailBool("fullyOccluded") {
			continue
		}
		if best == nil || inst.LogOdds > best.LogOdds {
			best = inst
		}
	}
	if best == nil {
		return nil
	}
	if best.LogOdds > 0 {
		best.Posterior = sigmoid(best.LogOdds)
	}
	best.EvaluatedAt = time.Now()
	return best
}

// probeHere runs the probers of a concept on a frame that carried no pixel
// evidence (a frame that did not change): the letter reader for what the
// pixels name (a key, a label), the pad's layout for a calculator's keys.
// True when something was run.
func (r *Runner) probeHere(ctx context.Context, obs *Observation, conceptID string) bool {
	if obs == nil || r.s == nil {
		return false
	}
	c, ok := r.s.graph.Get(conceptID)
	if !ok {
		return false
	}
	ran := false
	pads := false
	for _, p := range c.Probers {
		if p == "pixel.letters" {
			obs.ReadText = true
			if err := r.s.ensureEvidence(ctx, obs, "desktop.label", 0); err == nil {
				ran = true
			}
			if strings.HasPrefix(conceptID, "desktop.button-") {
				pads = true
			}
		} else if err := r.s.ensureEvidence(ctx, obs, conceptID, 0); err == nil {
			ran = true
		}
	}
	if pads {
		r.s.padKeysFromDigits(obs)
	}
	r.event("recognize", conceptID, "", fmt.Sprintf("the frame carried no evidence (nothing changed): looked for the %s here", c.Name))
	return ran
}

// recognize observes until an instance of the concept is identified: the
// best identified one, or for the background the largest.
func (r *Runner) recognize(ctx context.Context, conceptID string) *Instance {
	r.selectorMiss = ""
	if conceptID == "desktop" {
		if inst := r.backgroundInstance(conceptID); inst != nil {
			return inst
		}
	}
	if conceptID == "display" {
		// The whole display is the target of object-less requests; nothing to recognize.
		screen := obsRectSize(r)
		c, _ := r.s.graph.Get("display")
		name := "display"
		if c != nil {
			name = c.Name
		}
		inst := &Instance{ID: "display", ConceptID: conceptID, ConceptName: name, Rect: screen, Prior: 1, Posterior: 1, Identified: true, EvaluatedAt: time.Now()}
		r.ep.Instances = []*Instance{inst}
		return inst
	}
	// A named link far down a long page (a directory listing): the page is
	// scrolled down and looked at again before the pick settles for a
	// visible link that merely shares some of its words.
	pageScrolls := 0
	for i := 0; i < r.deps.RecognizeAttempts; i++ {
		obs := r.observe(ctx, true)
		if obs == nil {
			return nil
		}
		var best *Instance
		where := r.selectionWhere()
		lm := obs.Layers()
		visibleScore := func(inst *Instance) float64 {
			if lm == nil || inst == nil {
				return 1
			}
			l := lm.OwnerOfInstance(inst)
			if l == nil {
				return 1
			}
			if l.FullyOccluded {
				return 0
			}
			return 1 - 0.5*l.Occlusion
		}
		windowLike := r.s.graph.IsA(conceptID, "program") || conceptID == CWindow || r.s.graph.IsA(conceptID, CWindow)
		realWindow := func(i *Instance) bool {
			return i != nil && i.Anchor != nil && i.Anchor.ProberID == "x11.windows"
		}
		// A described look ("the little blue rectangle", "the orange button")
		// is what the request is about: what the look prober found and how
		// well it fits the description ranks the candidates before any other
		// evidence of the same concept (another prober seeing the same box,
		// or an icon the request did not describe).
		lookTarget := r.s.LookTarget() == conceptID && r.s.VisualHints() != nil && len(r.s.VisualHints().Colors) > 0
		var lookEvs []*Evidence
		lookFitOf := func(inst *Instance) (float64, bool) {
			if inst == nil {
				return 0, false
			}
			for _, e := range lookEvs {
				// The same thing seen another way (a label read inside the
				// button, a smaller box of it) is the thing the look found.
				overlap := e.Rect.Intersection(inst.Rect).Area()
				same := e.Rect.IoU(inst.Rect) >= 0.7 ||
					(abs64(e.Rect.X0-inst.Rect.X0) <= 6 && abs64(e.Rect.Y0-inst.Rect.Y0) <= 6) ||
					(inst.Rect.Area() > 0 && overlap*10 >= inst.Rect.Area()*7) ||
					(e.Rect.Area() > 0 && overlap*10 >= e.Rect.Area()*7)
				if same {
					s, _ := e.Details["lookScore"].(float64)
					return s, true
				}
			}
			return 0, false
		}
		better := func(a, b *Instance) bool {
			if b == nil {
				return true
			}
			if lookTarget {
				sa, oka := lookFitOf(a)
				sb, okb := lookFitOf(b)
				if oka != okb {
					return oka
				}
				if oka && sa != sb {
					return sa > sb
				}
			}
			// A window the window manager lists is the window itself; a word
			// read on it (its title, a menu line, a taskbar label) is only a
			// fragment of it — and a fragment is never what is moved, resized
			// or centered.
			if windowLike && realWindow(a) != realWindow(b) {
				return realWindow(a)
			}
			// With no place named ("the window"), the window in front of the
			// person (the active one) is the window meant.
			if where == "" && realWindow(a) && realWindow(b) {
				if ia, ib := a.Anchor.DetailBool("active"), b.Anchor.DetailBool("active"); ia != ib {
					return ia
				}
			}
			// A visible instance is preferred to one hidden behind another
			// layer; between similar candidates the named place decides.
			if va, vb := visibleScore(a), visibleScore(b); math.Abs(va-vb) > 0.05 {
				return va > vb
			}
			// The instance whose own text names what the request asks for
			// comes first ("the stable kernel tarball" on the page); between
			// equally named ones, reading order.
			if na, nb := r.instanceTextMatch(a), r.instanceTextMatch(b); na != nb {
				return na > nb
			} else if na > 0 && (abs64(a.Rect.Y0-b.Rect.Y0) > 6 || abs64(a.Rect.X0-b.Rect.X0) > 6) {
				if abs64(a.Rect.Y0-b.Rect.Y0) > 6 {
					return a.Rect.Y0 < b.Rect.Y0
				}
				return a.Rect.X0 < b.Rect.X0
			}
			// The instance where the request says it is comes first.
			if ka, kb := cornerScore(where, a.Rect, obs), cornerScore(where, b.Rect, obs); ka != kb {
				return ka > kb
			}
			// Then what was named or learned over what merely looks the part.
			if ta, tb := anchorTrust(a.Anchor), anchorTrust(b.Anchor); ta != tb {
				return ta > tb
			}
			return a.Posterior > b.Posterior
		}
		maxAnchors := r.s.config.MaxAnchors
		if r.s.graph.IsA(conceptID, "web.page.link") {
			// A page has many links: the one the request names may be far
			// down the page, past the first few anchors.
			maxAnchors = max(maxAnchors, 64)
		}
		// The request's words pick the thing acted on ("the button amd64"):
		// when the page has buttons and none of them reads as what was asked
		// for, the honest answer is that there is no such button on the page —
		// never a click on whichever button came first.
		sel := r.selectorWords()
		picked := len(sel) > 0 && r.s.graph.IsA(conceptID, "web.page.element")
		candidates, matched := 0, false
		var textPick *Instance // the candidate whose own text reads as the selector words
		textPickScore := 0
		instances := r.programInstances(ctx, obs, conceptID, maxAnchors)
		if conceptID == "web.page.element" {
			// "Any element of the page" ("click 'Dismiss for 7 days'"): the
			// page's link, button and text-block probers each propose their
			// elements — a text row, a button's box, a link's word — and the
			// request's words pick the one that says what it names.
			instances = nil
			for _, sub := range []string{"web.page.link", "web.page.button", "web.page.text-block"} {
				instances = append(instances, r.programInstances(ctx, obs, sub, maxAnchors)...)
			}
		}
		if picked && (conceptID == "web.page.button" || conceptID == "web.page.link") {
			// A page element named by its kind ("the Downloads button") may
			// be a link of the page where the page draws no filled button
			// (and the other way round): the request's words pick the element
			// by what it says, whichever kind of page element it is.
			sib := "web.page.link"
			if conceptID == "web.page.link" {
				sib = "web.page.button"
			}
			instances = append(instances, r.programInstances(ctx, obs, sib, maxAnchors)...)
		}
		if len(instances) == 0 && i == 0 && !windowLike && len(obs.Evidence(conceptID)) == 0 {
			// A frame that did not change since the last full look keeps no
			// pixel evidence (its probers were skipped): what was identified
			// on it before still is there, at the same place. With nothing
			// kept, the probers are run on this frame for the concept.
			if inst := r.keptInstance(conceptID, obs); inst != nil {
				r.event("recognize", conceptID, "", fmt.Sprintf("the screen did not change: the %s identified before is still at %s", inst.ConceptName, fmtRect(inst.Rect)))
				r.ep.Instances = []*Instance{inst}
				r.recogRef = obs
				return inst
			}
			if r.probeHere(ctx, obs, conceptID) {
				instances = r.programInstances(ctx, obs, conceptID, maxAnchors)
			}
		}
		if lookTarget {
			// The look prober runs inside the evaluation above (its evidence
			// is what proposes the described thing), so its boxes are read
			// now, after the evaluation.
			for _, e := range obs.Evidence(conceptID) {
				if e.ProberID == "pixel.look" {
					lookEvs = append(lookEvs, e)
				}
			}
		}
		// "open the first result" / "click the second result": the page's
		// links in reading order, the heading-sized ones (result titles) when
		// the page has them.
		nth := 0
		if r.ep != nil && r.ep.Target != nil {
			nth = intParam(r.ep.Target.Params, "nth")
		}
		var nthCands []*Instance
		for _, inst := range instances {
			if !inst.Identified || r.wasFailed(inst.Rect) || instanceMinimized(inst) {
				continue
			}
			if nth != 0 && r.s.graph.IsA(inst.ConceptID, "web.page.link") {
				nthCands = append(nthCands, inst)
				continue
			}
			candidates++
			if picked {
				// The words of the request pick the candidate: the one whose
				// label (or the line of the page it lies on) reads as they
				// do, the best match first — never just the best-looking box.
				if n := r.instanceTextMatch(inst); n > 0 {
					matched = true
					// The candidate whose own reading names what was asked for
					// ("which-2.23.tar.gz") beats one that merely shares words
					// with it ("which-2.16.tar.gz": which + 2 + tar — the reader
					// misread "tar.gz" on the 2.23 row as "t''r-M" and its
					// "23" was never counted): counting words can tie them, and
					// the tie went to the topmost row.
					score := n
					if r.phraseMatch(inst) {
						score += 1000
					}
					if textPick == nil || score > textPickScore || (score == textPickScore && better(inst, textPick)) {
						textPick, textPickScore = inst, score
					}
				}
			}
			// An icon on the desktop is never inside a panel: what the
			// pixels took for the icon there is a launcher (the panel's own
			// thing), not the thing to drag.
			if r.s.graph.IsA(inst.ConceptID, "desktop.icon") && !r.s.graph.IsA(inst.ConceptID, "desktop.launcher") && r.coveredByPanel(obs, inst.Rect) {
				r.event("recognize", inst.ConceptID, "", fmt.Sprintf("%s at %s lies in a panel: a launcher, not the desktop's icon", inst.ConceptName, fmtRect(inst.Rect)))
				continue
			}
			// An icon hidden behind a window (a browser page's pictures were
			// taken for icons) is not an icon on the desktop: acting on it
			// would click through the window in front. The desktop is shown
			// and the icon looked for when none is visible.
			if r.s.graph.IsA(inst.ConceptID, "desktop.icon") && inst.Anchor != nil && inst.Anchor.DetailBool("fullyOccluded") {
				r.event("recognize", inst.ConceptID, "", fmt.Sprintf("%s at %s lies behind a window: not an icon shown on the desktop", inst.ConceptName, fmtRect(inst.Rect)))
				continue
			}
			if conceptID == CWindow && r.bogusWindow(obs, inst) {
				continue
			}
			if conceptID == "background" {
				if best == nil || inst.Rect.Area() > best.Rect.Area() {
					best = inst
				}
				continue
			}
			// Something the way is to bring on screen is taken fresh when
			// it can be: what existed before is not the dialog a key opened.
			stale := r.before != nil && r.existedBefore(inst.Rect)
			bestStale := best != nil && r.existedBefore(best.Rect)
			if best == nil || (stale != bestStale && !stale) || (stale == bestStale && better(inst, best)) {
				best = inst
			}
		}
		if nth != 0 && len(nthCands) > 0 {
			best = pickNthInstance(nthCands, nth)
		} else if picked {
			// "download the link hello-2.12.tar.gz" on a long listing: a
			// visible link that only shares some words ("hello-2.10.tar.gz")
			// is not the one named. When the named link is not on screen the
			// page is scrolled down and read again (a few screens); a
			// versioned name never settles for another version — the honest
			// answer is that it is not on the page.
			if r.s.graph.IsA(conceptID, "web.page.link") && len(sel) > 0 && (textPick == nil || !r.phraseMatch(textPick)) && pageScrolls < 4 {
				if r.scrollPageDown(ctx, obs) {
					pageScrolls++
					i--
					continue
				}
			}
			if textPick != nil && !r.phraseMatch(textPick) && containsPageAnchor(sel) && !r.anchorWordsMatched(textPick) {
				// The named version is not among the links on the page: the
				// nearest one (another version) is not clicked in its place.
				// The digits are what decide: a candidate whose anchor digits
				// are the selector's ("Dismiss for 7 days" with letters the
				// letter reader misread, "7" the anchor) is the named thing
				// and is clicked; another version ("2.10" for "2.12") is not.
				r.selectorMiss = fmt.Sprintf("no %s matching %q on the page: a visible link with other words was not taken for it", shortName(conceptID), strings.Join(sel, " "))
				r.event("recognize", conceptID, "", r.selectorMiss)
				return nil
			}
			if best != nil && !matched {
				kind := shortName(conceptID)
				if c, ok := r.s.graph.Get(conceptID); ok && c.Name != "" {
					kind = strings.TrimPrefix(strings.ToLower(c.Name), "page ")
				}
				things := kind + "s"
				if candidates == 1 {
					things = kind
				}
				r.selectorMiss = fmt.Sprintf("no %s matching %q on the page (%d %s seen, none reads as that)", kind, strings.Join(sel, " "), candidates, things)
				r.event("recognize", conceptID, "", r.selectorMiss)
				return nil
			}
			if textPick != nil {
				best = textPick
			}
		}
		if best != nil {
			r.ep.Instances = []*Instance{best}
			r.recogRef = obs
			return best
		}
		// A desktop icon hidden behind the windows on the workspace: the
		// desktop is shown (its windows minimized, what "show desktop" does)
		// and the icon is looked for again — a request about an icon that is
		// covered is still about the icon, never an honest "no icon on screen"
		// while the icon is simply behind a window.
		if best == nil && i == 0 && r.s.graph.IsA(conceptID, "desktop.icon") && r.uncoverDesktop(ctx) {
			continue
		}
		if i < r.deps.RecognizeAttempts-1 {
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(r.deps.RetryDelay):
			}
		}
	}
	return nil
}

// pickNthInstance picks the nth (1-based; -1 the last) link row of a page in
// reading order: top to bottom, left to right within a row. The words of one
// row (a link's title is read word by word) are one row; the heading-sized
// rows (a search engine's result titles) are the pool when the page has any
// — the navigation links above the results are not results.
func pickNthInstance(cands []*Instance, nth int) *Instance {
	if len(cands) == 0 {
		return nil
	}
	var headings []*Instance
	for _, c := range cands {
		if c.Anchor != nil && c.Anchor.DetailBool("heading") {
			headings = append(headings, c)
		}
	}
	pool := headings
	if len(pool) == 0 {
		pool = cands
	}
	// One row per line of text: the leftmost word of each.
	type row struct {
		inst *Instance
		key  string
		y    int
	}
	var rows []row
	band := func(y int) int { return y / 12 }
	for _, c := range pool {
		key := ""
		if c.Anchor != nil {
			key = c.Anchor.DetailString("line")
		}
		if key == "" {
			key = fmt.Sprintf("y%d", band(c.Rect.Y0))
		}
		placed := false
		for i := range rows {
			if rows[i].key == key {
				if c.Rect.X0 < rows[i].inst.Rect.X0 {
					rows[i].inst = c
				}
				placed = true
				break
			}
		}
		if !placed {
			rows = append(rows, row{inst: c, key: key, y: band(c.Rect.Y0)})
		}
	}
	sort.SliceStable(rows, func(i, j int) bool {
		if rows[i].y != rows[j].y {
			return rows[i].y < rows[j].y
		}
		return rows[i].inst.Rect.X0 < rows[j].inst.Rect.X0
	})
	if nth < 0 {
		return rows[len(rows)-1].inst
	}
	if nth > len(rows) {
		return nil
	}
	return rows[nth-1].inst
}

// webSearch looks a question or a name up on the web: the browser is opened
// (or brought forward) and the search engine's page for the words is shown.
// It is a plain page request of the browser (the same flow as "go to a
// site"), and the browser showing the results confirms it.
func (r *Runner) webSearch(ctx context.Context, res *Resolution) error {
	query, _ := res.Params["query"].(string)
	query = strings.TrimSpace(query)
	if query == "" {
		return r.fail(ctx, "no words were given to search the web for")
	}
	u := "https://duckduckgo.com/?q=" + url.QueryEscape(query)
	r.event("plan", "web.search-engine", "browser", fmt.Sprintf("web search for %q: %s", query, u))
	// The browser already shows this search's results: the search is done
	// (loading the same page again would never "change" the page shown).
	if shown := r.browserAddress(ctx); strings.Contains(strings.ToLower(shown), "duckduckgo.com") && addressHasQuery(shown, query) {
		r.event("judge", "web.search-engine", "browser", fmt.Sprintf("the browser already shows the search results for %q", query))
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("searched the web for %q: the browser shows the search engine's results", query))
	}
	if err := r.runSubRequest(ctx, "go to "+u, "searching the web for "+query); err != nil {
		return r.fail(ctx, fmt.Sprintf("the web search for %q did not open: %v", query, err))
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("searched the web for %q: the browser shows the search engine's results", query))
}

// clearDesktopSelection clicks on an empty spot of the desktop so a just
// dragged icon is no longer selected: its label returns to its normal
// colours and reads as its name again.
func (r *Runner) clearDesktopSelection(ctx context.Context) {
	if r.deps.Actuator == nil {
		return
	}
	obs := r.actionObservation()
	if obs == nil {
		obs = r.observe(ctx, false)
	}
	if obs == nil {
		return
	}
	var busy []Rect
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized && w.Width > 0 && w.Height > 0 {
			busy = append(busy, w.rect().Pad(8))
		}
	}
	for _, id := range []string{CIcon, "desktop.panel", "desktop.launcher"} {
		for _, e := range obs.Evidence(id) {
			busy = append(busy, e.Rect.Pad(24))
		}
	}
	free := func(x, y int) bool {
		for _, b := range busy {
			if b.ContainsPoint(x, y) {
				return false
			}
		}
		return true
	}
	spot := image.Pt(-1, -1)
	for _, c := range []image.Point{
		{X: obs.W - 80, Y: obs.H - 80}, {X: obs.W / 2, Y: obs.H - 120},
		{X: obs.W - 120, Y: obs.H / 2}, {X: obs.W / 4, Y: obs.H - 80},
		{X: 80, Y: obs.H - 80}, {X: obs.W - 80, Y: 80},
	} {
		if free(c.X, c.Y) {
			spot = c
			break
		}
	}
	if spot.X < 0 {
		// A coarse grid across the screen: the first empty spot of the desktop.
		for y := obs.H / 6; y < obs.H-40 && spot.X < 0; y += 48 {
			for x := obs.W / 6; x < obs.W-40 && spot.X < 0; x += 48 {
				if free(x, y) {
					spot = image.Pt(x, y)
				}
			}
		}
	}
	if spot.X < 0 {
		r.event("act", "desktop", "", "no empty spot of the desktop was found to clear the icon's selection")
		return
	}
	if err := r.deps.Actuator.MoveTo(ctx, spot.X, spot.Y); err != nil {
		return
	}
	sleepCtx(ctx, 60*time.Millisecond)
	if err := r.deps.Actuator.Click(ctx, spot.X, spot.Y); err == nil {
		r.event("act", "desktop", "", fmt.Sprintf("clicked the empty desktop at (%d,%d) to clear the icon's selection highlight", spot.X, spot.Y))
		sleepCtx(ctx, 120*time.Millisecond)
	}
}

// selectionWhere is the screen region a request says the thing is in ("the
// right terminal window"): only an action that picks among things has one.
// For a window that is moved, centered, resized or tiled, the place named is
// the destination, not which window is meant — the window in front (active)
// is the one a bare "the window" means.
func (r *Runner) selectionWhere() string {
	if r.ep == nil || r.ep.Target == nil {
		return ""
	}
	switch r.ep.Target.ActionID {
	case "act.move", "act.drag":
		// A side word before the destination names which window is meant
		// ("move the left calculator window to the right side"); the
		// destination itself is the corner, not "where".
		where, _ := r.ep.Target.Params["where"].(string)
		return where
	case "act.center", "act.resize", "act.tile", "act.cover", "act.maximize":
		return ""
	}
	where, _ := r.ep.Target.Params["where"].(string)
	return where
}

// anchorTrust ranks what proposed an instance: a name read on screen or a
// learned pattern is specific; a generic shape prober proposes many things.
func anchorTrust(a *Evidence) int {
	if a == nil {
		return 0
	}
	switch a.ProberID {
	case "x11.windows":
		return 5 // the window manager's account outranks any pixel guess
	case "pixel.letters", "pixel.prototype":
		return 3
	case "pixel.cover":
		return 2
	case "pixel.panel-items", "pixel.popup", "pixel.frame", "pixel.regions":
		return 1
	}
	return 1
}

// cornerScore grades how well a rect lies in the screen region a request
// named (1 when nothing was named).
func cornerScore(where string, r Rect, obs *Observation) float64 {
	if where == "" || r.Area() == 0 {
		return 1
	}
	cx, cy := r.Center()
	fx, fy := float64(cx)/float64(max(1, obs.W)), float64(cy)/float64(max(1, obs.H))
	switch where {
	case "top-left":
		return 1 - (fx+fy)/2
	case "top-right":
		return 1 - ((1-fx)+fy)/2
	case "bottom-left":
		return 1 - (fx+(1-fy))/2
	case "bottom-right":
		return 1 - ((1-fx)+(1-fy))/2
	case "top":
		return 1 - fy
	case "bottom":
		return fy
	case "left":
		return 1 - fx
	case "right":
		return fx
	case "middle", "center":
		return 1 - (math.Abs(fx-0.5) + math.Abs(fy-0.5))
	}
	return 1
}

// backgroundInstance is a spot of desktop background not covered by any
// identified concept: where "right click the desktop" happens.
func (r *Runner) backgroundInstance(conceptID string) *Instance {
	screen := obsRectSize(r)
	var lm *LayerModel
	if obs := r.actionObservation(); obs != nil {
		lm = obs.Layers()
	}
	covered := func(x, y int) bool {
		if lm != nil {
			if top := lm.TopOpaqueAt(x, y); top != nil && top.Kind != LayerDesktop {
				return true
			}
		}
		for _, inst := range r.ep.OnScreen {
			if inst.ConceptID == "desktop.cursor" || inst.ConceptID == conceptID {
				continue
			}
			if inst.Rect.Pad(24).ContainsPoint(x, y) {
				return true
			}
		}
		return false
	}
	cx, cy := screen.Center()
	c, _ := r.s.graph.Get(conceptID)
	name := conceptID
	if c != nil {
		name = c.Name
	}
	found := func(x, y int) *Instance {
		if x < screen.X0+20 || x >= screen.X1-20 || y < screen.Y0+20 || y >= screen.Y1-20 || covered(x, y) {
			return nil
		}
		inst := &Instance{ID: "desktop", ConceptID: conceptID, ConceptName: name, Rect: Rect{X0: x - 20, Y0: y - 20, X1: x + 20, Y1: y + 20}, Prior: 1, Posterior: 1, Identified: true, EvaluatedAt: time.Now()}
		r.ep.Instances = []*Instance{inst}
		return inst
	}
	for _, p := range [][2]int{{cx, cy}, {screen.X0 + screen.W()/5, cy}, {screen.X1 - screen.W()/5, cy}, {cx, screen.Y0 + screen.H()/4}, {cx, screen.Y1 - screen.H()/4}, {screen.X0 + screen.W()/3, screen.Y0 + screen.H()/3}, {screen.X1 - screen.W()/3, screen.Y1 - screen.H()/3}} {
		if inst := found(p[0], p[1]); inst != nil {
			return inst
		}
	}
	// With windows, panels, icons and menus occupying the usual spots, scan
	// the screen for any uncovered patch (preferring one nearest the centre).
	bestDist := math.MaxInt
	var bx, by int
	for y := screen.Y0 + 28; y < screen.Y1; y += 24 {
		for x := screen.X0 + 28; x < screen.X1; x += 24 {
			if covered(x, y) {
				continue
			}
			// Require a little clearance from the edges of whatever is near.
			if covered(x-12, y) || covered(x+12, y) || covered(x, y-12) || covered(x, y+12) {
				continue
			}
			if d := abs64(x-cx) + abs64(y-cy); d < bestDist {
				bestDist, bx, by = d, x, y
			}
		}
	}
	if bestDist != math.MaxInt {
		return found(bx, by)
	}
	return nil
}

// instanceWithPart returns, among the identified instances of a concept on
// the recognition frame, one that contains an instance of the part the way
// acts on (nil when none does).
func (r *Runner) instanceWithPart(ctx context.Context, conceptID string, plan Plan) *Instance {
	part := plan.Target
	if part == "" {
		part = plan.Scope
	}
	if r.recogRef == nil || part == "" {
		return nil
	}
	var best *Instance
	cands := r.programInstances(ctx, r.recogRef, conceptID, 12)
	where := r.selectionWhere()
	isActive := func(i *Instance) bool { return i != nil && i.Anchor != nil && i.Anchor.DetailBool("active") }
	for _, inst := range cands {
		if !inst.Identified || r.wasFailed(inst.Rect) || instanceMinimized(inst) || (conceptID == CWindow && r.bogusWindow(r.recogRef, inst)) {
			continue
		}
		within := r.s.ExtentOn(ctx, r.recogRef, inst)
		within.Y0 = max(0, within.Y0-60)
		if r.s.findInside(ctx, r.recogRef, part, within) != nil {
			// The instance where the request says it is comes first ("the
			// right terminal window"); with no place named, the window in
			// front (the active one) is the one meant; only then the largest.
			if best == nil {
				best = inst
				continue
			}
			ka, kb := cornerScore(where, inst.Rect, r.recogRef), cornerScore(where, best.Rect, r.recogRef)
			switch {
			case ka != kb:
				if ka > kb {
					best = inst
				}
			case isActive(inst) != isActive(best):
				if isActive(inst) {
					best = inst
				}
			case inst.Rect.Area() > best.Rect.Area():
				best = inst
			}
		}
	}
	return best
}

// bogusWindow reports a "window" the pixels describe but that is not one:
// the panel with its task list read as a header over a window, or the whole
// screen read as a window. The window manager's own windows are never bogus.
func (r *Runner) bogusWindow(obs *Observation, inst *Instance) bool {
	if obs == nil || inst == nil {
		return false
	}
	if inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
		return false
	}
	if r.coveredByPanel(obs, inst.Rect) {
		return true
	}
	if inst.Rect.W() >= obs.W*95/100 && inst.Rect.H() >= obs.H*95/100 {
		return true
	}
	// A strip as wide as the screen and only a header high is a panel or a
	// header read as a window, not a window.
	if inst.Rect.H() < 110 && inst.Rect.W() >= obs.W*60/100 {
		return true
	}
	return false
}

func (r *Runner) wasFailed(rect Rect) bool {
	for _, f := range r.failed {
		if f.IoU(rect) >= 0.5 {
			return true
		}
	}
	return false
}

// actionObservation is the frame the current action's target was recognized
// on (or the latest frame when recognition did not keep one).
func (r *Runner) actionObservation() *Observation {
	if r.recogRef != nil {
		return r.recogRef
	}
	return r.s.LatestFrame()
}

// UsesPointer reports whether the plan aims the pointer at the target before
// or while acting. Key and command-only ways do not have a click point.
func (pl Plan) UsesPointer() bool {
	switch pl.Primitive {
	case "act.move", "act.click", "act.double-click", "act.right-click", "act.scroll":
		return true
	case "act.type":
		if key, _ := pl.Params["key"].(string); key != "" {
			return false
		}
		return true
	}
	return false
}

// actedWindowID returns the WM window (from the pre-action list) that best
// matches the acted rectangle.
func (r *Runner) actedWindowID(inst *Instance) uint32 {
	if inst == nil || len(r.x11Before) == 0 {
		return 0
	}
	best, bestArea := uint32(0), 0
	for _, w := range r.x11Before {
		if !w.app() || w.Minimized || w.ID == 0 {
			continue
		}
		if a := w.rect().Intersection(inst.Rect).Area(); a > bestArea {
			best, bestArea = w.ID, a
		}
	}
	return best
}

// actedWindowStillListed reports whether the window that was acted on is
// still present in the window manager's list of the current frame.
func (r *Runner) actedWindowStillListed(obs *Observation, inst *Instance) bool {
	id := r.actedWindowID(inst)
	if id == 0 || obs == nil {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if w.ID == id && !w.Minimized {
			return true
		}
	}
	return false
}

func layerConceptMatches(conceptID string, kind LayerKind) bool {
	switch conceptID {
	case CWindow, "program":
		return kind == LayerWindow || kind == LayerDialog
	case "desktop.dialog":
		return kind == LayerDialog
	case CMenu, "desktop.context-menu", "desktop.dropdown", "desktop.applications-menu":
		return kind == LayerMenu || kind == LayerContextMenu || kind == LayerWindowMenu || kind == LayerPopup
	case CPanel, "desktop.dock":
		return kind == LayerPanel
	case CIcon:
		return kind == LayerIcon
	}
	return true
}

// occludedNotGone reports whether the acted concept is still present but
// hidden (wholly or partly) behind another layer. A covered dialog is not a
// closed dialog; the layer model can still see it in the WM list or infer it
// from the previous frame.
func (r *Runner) occludedNotGone(obs *Observation, inst *Instance, conceptID string) bool {
	if obs == nil || inst == nil {
		return false
	}
	if r.actedWindowID(inst) != 0 {
		// With a WM list, presence is ground truth: still listed = still open.
		return r.actedWindowStillListed(obs, inst)
	}
	lm := obs.Layers()
	if lm == nil {
		return false
	}
	l := lm.OwnerOfInstance(inst)
	if l == nil || !layerConceptMatches(conceptID, l.Kind) {
		return false
	}
	if l.Inferred || l.Occlusion > 0.02 || l.FullyOccluded {
		return true
	}
	return false
}

// visibleTargetPoint finds a clickable point of targetRect that is not under
// an opaque layer above the target's own layer. The owner is looked up from
// the target's concept (menu entries belong to menus, buttons to windows,
// dialogs to dialogs); sub is the representative or a part being acted on.
// When no part is visible it returns ok=false and a human-readable reason.
func (r *Runner) visibleTargetPoint(obs *Observation, inst, sub, acted *Instance, targetRect Rect, cx, cy int) (image.Point, string, bool) {
	if obs == nil || inst == nil {
		return image.Pt(cx, cy), "", true
	}
	lm := obs.Layers()
	if lm == nil {
		return image.Pt(cx, cy), "", true
	}
	// The layer the instance belongs to owns the rectangle: the window the
	// evidence was read from (its layer annotation) or the window manager's
	// id. The rectangle alone is ambiguous when several windows are stacked:
	// the browser's address bar lies in the browser window even when other
	// windows lie under it.
	owner := lm.OwnerOfInstance(inst)
	if sub != nil && sub == r.rep {
		owner = lm.OwnerOfInstance(sub)
	}
	if owner == nil && acted != nil {
		owner = lm.OwnerOfInstance(acted)
	}
	if pt, ok := lm.ClickPointFor(targetRect, owner, image.Pt(cx, cy), true); ok {
		return pt, "", true
	}
	if owner == nil {
		return image.Pt(cx, cy), "", true
	}
	occ := lm.Occluders(targetRect, owner)
	names := make([]string, 0, len(occ))
	for _, o := range occ {
		name := string(o.Kind)
		if o.Title != "" {
			name = o.Title
		}
		names = append(names, name)
	}
	if len(names) > 0 {
		return image.Pt(cx, cy), fmt.Sprintf("the %s is fully covered by %s", inst.ConceptName, strings.Join(names, ", ")), false
	}
	return image.Pt(cx, cy), fmt.Sprintf("the %s has no visible part", inst.ConceptName), false
}

// actAndVerify performs one plan on an instance and verifies the expected
// consequence within its time window.
// actAndVerify performs the action of a way and waits for its expectation. A
// pointer action that changed nothing at all — the screen is exactly as it
// was — is sent once more before the attempt is given up: a window manager
// can take the first press only to focus the window, and clicking again is
// what a person does.
func (r *Runner) actAndVerify(ctx context.Context, res *Resolution, plan Plan, inst *Instance, attempt int) (bool, Attempt) {
	ok, att := r.actAndVerifyOnce(ctx, res, plan, inst, attempt)
	if ok || !att.NoEffect || ctx.Err() != nil || r.deps.Actuator == nil {
		return ok, att
	}
	r.event("recover", res.ConceptID, "", fmt.Sprintf("%s changed nothing at all (only the focus may have been taken): the same action is sent once more", plan.Primitive))
	ok2, att2 := r.actAndVerifyOnce(ctx, res, plan, inst, attempt)
	if !ok2 && att2.Note == "" {
		att2.Note = att.Note
	}
	return ok2, att2
}

func (r *Runner) actAndVerifyOnce(ctx context.Context, res *Resolution, plan Plan, inst *Instance, attempt int) (bool, Attempt) {
	r.setPhase(PhaseAct)
	r.lastGeom = nil
	att := Attempt{Index: attempt, InstanceID: inst.ID, Rect: inst.Rect, Posterior: round(inst.Posterior, 3), ActionID: plan.Primitive, At: time.Now(), Chain: inst.Chain, PlanEdge: plan.EdgeID,
		Goal: plan.Goal, ConceptID: inst.ConceptID}
	// The screen may have changed since the instance was recognized (a person
	// moved the window, the page scrolled): check the target against a fresh
	// frame before aiming. A moved thing is aimed at where it is now; a gone
	// thing stops the attempt instead of clicking where it was.
	r.interrupted, r.interruptDismissed = nil, false
	// Changing the background's color: if windows cover the desktop, minimize
	// them first — the color change is then seen and verified on the
	// desktop's own pixels (and the windows are shown again when done).
	if plan.Primitive == "act.run" && isColorSetting(res) && (isBackgroundThing(r.s.graph, res.ConceptID) || isBackgroundThing(r.s.graph, res.ActOn)) {
		if host, _ := plan.Params["host"].(bool); host {
			r.uncoverDesktopForBackground(ctx)
		}
	}
	if fresh, note, ok := r.revalidateInstance(ctx, inst.ConceptID, inst); !ok {
		att.Outcome = "error"
		att.Note = note
		r.event("revalidate", inst.ConceptID, "", note)
		return false, att
	} else if note != "" {
		r.event("revalidate", inst.ConceptID, "", note)
		inst = fresh
		att.Rect = inst.Rect
		att.InstanceID = inst.ID
	}
	// Acting on a window (moving, centering, resizing, tiling): what is acted
	// on is the whole window the window manager knows, never a word read on it.
	if plan.Primitive == "act.drag" {
		if f := r.s.LatestFrame(); f != nil {
			if up := r.windowInstanceFor(f, inst); up != nil && up != inst {
				inst = up
				att.Rect = inst.Rect
				att.InstanceID = inst.ID
			}
		}
	}
	if t, _ := plan.Params["text"].(string); t != "" {
		att.Text = t
	} else if t, _ := res.Params["text"].(string); t != "" {
		att.Text = t
	}
	cx, cy := inst.Rect.Center()
	targetRect := inst.Rect
	sub := (*Instance)(nil)
	r.plan = plan
	r.before = r.windowsBefore()
	r.x11Before = nil
	if f := r.s.LatestFrame(); f != nil {
		r.x11Before = x11WindowsOf(f)
		att.WindowID = windowActedOn(f, inst.Rect)
	}
	// The window manager's application windows just before the action: undo
	// compares them with the ones after it to know what the action opened or
	// closed.
	att.WindowsBefore = appWindowIDs(r.x11Before)
	if r.rep != nil && plan.Target != "" {
		// The way acts on the representative (icon/launcher) of the target.
		// A target found inside what represents it (a menu entry naming the
		// program, inside the menu) is acted on where it is, not in the
		// middle of the menu.
		if !(r.rep.Rect.Pad(6).ContainsPoint(cx, cy) && inst.Rect.Area() < r.rep.Rect.Area()/2) {
			sub = r.rep
			targetRect = sub.Rect
			cx, cy = sub.Rect.Center()
		}
	} else if tgt := plan.Target; tgt != "" && tgt != res.ConceptID {
		// The way acts on a part of the target (e.g. the close button of a window).
		within := r.s.ExtentOn(ctx, r.recogRef, inst)
		within.Y0 = max(0, within.Y0-60) // the title bar is above the client area
		if inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
			// A window the window manager lists has exact geometry: its own
			// parts lie on it or in its header band — never merge in the parts
			// of another window that merely overlaps it (a browser behind a
			// Thunar window would lend it its close button).
			within = inst.Rect
			within.Y0 = max(0, within.Y0-60)
		}
		sub = r.s.findInside(ctx, r.recogRef, tgt, within)
		if sub != nil && !within.Pad(80).ContainsPoint(sub.Rect.Center()) {
			// A part far outside the thing it should be on is another
			// window's (a maximized window's header buttons sit at the far
			// right of the screen, over the same band): not this part.
			r.event("act", tgt, "", fmt.Sprintf("the %s found at %v is outside the %s at %v: not used", shortName(tgt), sub.Rect, res.ConceptName, inst.Rect))
			sub = nil
		}
		if sub == nil {
			// A window the window manager lists can be maximized by its id
			// when its maximize button cannot be read from the pixels.
			if tgt == "desktop.window-button.maximize" && res.ActionID == "act.maximize" {
				if wid := x11WindowIDOf(inst); wid != 0 && r.maximizeWindowByID(ctx, wid) {
					att.Outcome = "met"
					att.Note = fmt.Sprintf("maximized through the window manager (id %d): its maximize button could not be read on screen", wid)
					r.event("act", inst.ConceptID, "x11.windows", att.Note)
					return true, att
				}
			}
			att.Outcome = "error"
			if c, ok := r.s.graph.Get(tgt); ok {
				att.Note = fmt.Sprintf("no %s found inside the %s", c.Name, res.ConceptName)
			} else {
				att.Note = "no " + tgt + " found inside the " + res.ConceptName
			}
			r.event("act", tgt, "", att.Note)
			return false, att
		}
		targetRect = sub.Rect
		cx, cy = sub.Rect.Center()
	}
	// If the acted instance (or its sub-target, e.g. fm.working-area) probed a
	// specific empty clickRect, aim there instead of the bounding-box center.
	acted := inst
	if sub != nil {
		acted = sub
	}
	if acted != nil && acted.Anchor != nil && acted.Anchor.Details != nil {
		if v, ok := acted.Anchor.Details["clickRect"].(map[string]int); ok {
			cr := Rect{X0: v["x0"], Y0: v["y0"], X1: v["x1"], Y1: v["y1"]}
			if !cr.Empty() {
				targetRect = cr
				cx, cy = cr.Center()
			}
		}
	}
	if plan.Params["where"] == "outside" {
		cx, cy = outsidePoint(inst.Rect, obsRectSize(r))
	} else if plan.UsesPointer() {
		// A target may be partially covered (a dialog behind a window, a
		// working area under a menu, an icon under a context menu). Aim at a
		// visible fragment instead of clicking through the covering layer.
		if obs := r.actionObservation(); obs != nil {
			pt, note, ok := r.visibleTargetPoint(obs, inst, sub, acted, targetRect, cx, cy)
			if ok {
				if pt.X != cx || pt.Y != cy {
					r.event("act", inst.ConceptID, "pixel.layers", fmt.Sprintf("%s is partly covered: aiming at its visible part (%d,%d) instead of (%d,%d)", inst.ConceptName, pt.X, pt.Y, cx, cy))
				}
				cx, cy = pt.X, pt.Y
			} else if note != "" {
				att.Outcome = "error"
				att.Note = note
				r.event("act", inst.ConceptID, "pixel.layers", att.Note)
				return false, att
			}
		}
	}
	r.subtask(3, fmt.Sprintf("%s: %s at (%d,%d)", plan.Goal, plan.Primitive, cx, cy), true, nil)
	r.lastActed = inst.Rect
	// The acted thing as it is right before the action (a plain capture: no
	// probing) — the reference for what the action changed inside its box.
	r.actRef = nil
	if r.deps.Capture != nil {
		if img, err := r.deps.Capture(ctx); err == nil {
			r.actRef = NewObservation(0, img, nil) // not a frame of the ring: a plain reference image
			r.actRef.space = r.s
		}
	}
	actStart := time.Now()
	params := plan.Params
	if params == nil {
		params = map[string]any{}
	}
	var actErr error
	var payload map[string]interface{}
	dragDesc := ""

	typedInTerminal := false // the command went into a terminal window, not the host
	waitedMs := 0            // an explicit wait: the time passing is the confirmation
	switch plan.Primitive {
	case "act.move":
		actErr = r.deps.Actuator.MoveTo(ctx, cx, cy)
		payload = map[string]interface{}{"action": "mouseMove", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
	case "act.double-click":
		actErr = r.deps.Actuator.DoubleClick(ctx, cx, cy)
		payload = map[string]interface{}{"action": "mouseClickLeftDouble", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
	case "act.right-click":
		actErr = r.deps.Actuator.RightClick(ctx, cx, cy)
		payload = map[string]interface{}{"action": "mouseClickRight", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
	case "act.scroll":
		amount := -3
		dir, _ := res.Params["direction"].(string)
		speed, _ := res.Params["speed"].(string)
		if dir == "up" {
			amount = 3
		}
		if n := intParam(res.Params, "dy"); n != 0 { // "scroll down 300 pixels": about 80 px per wheel click
			amount = max(-20, min(20, -n/80))
		}
		// The speed is the size of the step: "very slowly" turns the wheel a
		// notch, "slowly" two, "fast" six — and the detail names it.
		if speed != "" {
			step := 3
			switch speed {
			case "very slowly":
				step = 1
			case "slowly":
				step = 2
			case "fast":
				step = 6
			}
			if amount < 0 {
				amount = -step
			} else {
				amount = step
			}
			params["speed"] = speed
		}
		if dir != "" {
			params["direction"] = dir
		}
		actErr = r.deps.Actuator.Scroll(ctx, cx, cy, amount)
		payload = map[string]interface{}{"action": "scrollSmooth", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}, "duration": amount}
	case "act.drag":
		dragDesc = ""
		// A window the window manager lists: its geometry (centered, moved, a
		// corner of the work area, half the screen, a size, one axis
		// maximized) is set through the window manager — the same result as
		// dragging its frame, done exactly, and the frame is read back. The
		// pointer drag stays the way for everything without a window-manager
		// window (a desktop icon, a bare X server).
		geomApplied := false
		if obsG := r.actionObservation(); obsG != nil {
			if w := r.x11WindowFor(obsG, inst); w != nil {
				work := desktopWorkArea(obsG)
				if work.Empty() {
					work = obsRectSize(r)
				}
				target, perr := placeTargetFree(res, plan, w.rect(), work, obsG, w.ID)
				if errors.Is(perr, errAlreadyThere) {
					r.event("act", inst.ConceptID, "", fmt.Sprintf("%s: already there (%s)", plan.Goal, perr))
					att.Outcome, att.Note = "met", "already there"
					return true, att
				}
				if perr == nil {
					g, gerr := r.applyWindowGeometry(ctx, obsG, w.ID, target, res)
					if gerr == nil {
						r.lastGeom = &g
						geomApplied = true
						dragDesc = fmt.Sprintf("%s: window manager placed the frame at (%d,%d) %dx%d", plan.Goal, g.Actual.X0, g.Actual.Y0, g.Actual.W(), g.Actual.H())
						cx, cy = g.Actual.Center()
						payload = map[string]interface{}{"action": "windowGeometry", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
					} else if !errors.Is(gerr, errGeometryFailed) {
						actErr = gerr
					}
				} else if !errors.Is(perr, errNoTarget) {
					actErr = perr
				}
			}
		}
		if !geomApplied && actErr == nil {
			gx, gy, tx, ty, derr := r.dragGeometry(res, plan, inst)
			if errors.Is(derr, errAlreadyThere) {
				// How a person would see it: the window is already where it was asked to be.
				r.event("act", inst.ConceptID, "", fmt.Sprintf("%s: already there (%s)", plan.Goal, derr))
				att.Outcome, att.Note = "met", "already there"
				return true, att
			}
			if derr != nil {
				actErr = derr
			} else {
				dragDesc = fmt.Sprintf("%s: drag (%d,%d) → (%d,%d)", plan.Goal, gx, gy, tx, ty)
				cx, cy = gx, gy
				actErr = r.deps.Actuator.DragTo(ctx, gx, gy, tx, ty)
			}
			payload = map[string]interface{}{"action": "dragSmooth", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
		}
	case "act.run":
		cmd, ferr := r.fillPlanCommand(res, &plan)
		if ferr != nil {
			actErr = ferr
		} else if cmd == "" {
			actErr = fmt.Errorf("no command to run")
		} else if host, _ := params["host"].(bool); host && r.deps.PreferTerminal && r.terminalForCommand(ctx) != nil {
			// The request opened a terminal for this (or names one): the command
			// is typed there, where the user sees it run — not on the host in
			// the back. Confirmation is the terminal's output changing.
			cmd = rootBrowserFlags(cmd)
			term := r.terminalForCommand(ctx).rect()
			tx, ty := term.X0+term.W()/2, term.Y1-max(24, term.H()/10)
			r.event("act", "desktop.terminal", "x11.windows", fmt.Sprintf("command typed in the terminal at (%d,%d): %s", tx, ty, cmd))
			_ = r.deps.Actuator.Click(ctx, tx, ty)
			sleepCtx(ctx, 150*time.Millisecond)
			if actErr = r.deps.Actuator.TypeText(ctx, cmd); actErr == nil {
				if actErr = r.deps.Actuator.TapKey(ctx, "enter", nil); actErr == nil {
					// What the command prints comes after the echo of the command itself.
					sleepCtx(ctx, 300*time.Millisecond)
					r.typedRef, r.typedRect = r.observe(ctx, false), term
				}
			}
			typedInTerminal = true
		} else if host, _ := params["host"].(bool); host {
			// A browser started as root needs --no-sandbox (it exits at once
			// otherwise): the same flags the open-by-command way adds.
			cmd = rootBrowserFlags(cmd)
			if params["verify"] == "exit" {
				actErr = r.deps.Actuator.RunSync(ctx, cmd)
			} else {
				actErr = r.deps.Actuator.Run(ctx, cmd)
			}
		} else if looksLikeShellScript(cmd) {
			// The desktop's run dialog (KDE's KRunner, Xfce's Application
			// Finder) starts one program: it is not a shell, and a compound
			// command typed there runs nowhere (or in the wrong program). A
			// shell command runs on the host instead.
			r.event("act", "desktop.run-dialog", "", "the run dialog is not a shell: the command is run on the host instead: "+cmd)
			actErr = r.deps.Actuator.RunSync(ctx, cmd)
		} else {
			// Typed where the desktop runs commands: its field has the focus.
			// The dialog keeps what was typed before (Xfce's Application Finder
			// does), so the field is selected first and the command replaces it.
			if r.actOnRunDialog(plan, inst) {
				_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
			}
			if actErr = r.deps.Actuator.TypeText(ctx, cmd); actErr == nil {
				actErr = r.deps.Actuator.TapKey(ctx, "enter", nil)
			}
		}
		payload = map[string]interface{}{"action": "runCommand", "actionSequenceId": 3, "inputString": cmd}
		if params["verify"] == "exit" {
			payload["exitOk"] = actErr == nil
		}
	case "act.type":
		text, _ := res.Params["text"].(string)
		if t, _ := params["text"].(string); t != "" {
			// "{name}" is the thing's own name as a person would type it to
			// find it (the "settings"/"program" suffix of a concept's name
			// is not part of what the program is called).
			if strings.Contains(t, "{name}") {
				n := res.ConceptName
				for _, suffix := range []string{" settings", " program", " window"} {
					n = strings.TrimSuffix(n, suffix)
				}
				t = strings.ReplaceAll(t, "{name}", n)
				params["text"] = t
			}
			// A web address typed into a field ("{url}", "{domain}"): the
			// request's address, with its scheme for a URL.
			if strings.Contains(t, "{url}") || strings.Contains(t, "{domain}") {
				if filled, ferr := r.fillCommand(res, t); ferr == nil {
					t = filled
					params["text"] = t
				}
			}
			text = t
		}
		if name, _ := res.Params["name"].(string); name != "" && text == "" {
			text = name // the name of the thing being created
		}
		if text == "" {
			actErr = fmt.Errorf("nothing to type was said")
		} else if keys := planKeySequence(params); len(keys) > 0 {
			// A way that opens the field with keys (Ctrl+T opens a new tab,
			// Ctrl+L focuses the address bar), then types and presses Enter:
			// the keys go to the window the target lives in. A site asked to
			// open in a new tab opens one first.
			if params["target"] == "browser.url-bar" && browserNewTabWanted(r.deps.Request) && !containsString(keys, "ctrl+t") {
				keys = append([]string{"ctrl+t"}, keys...)
			}
			r.ensureFocused(ctx, inst)
			for _, key := range keys {
				if k, m, ok := normalizeKey(key); ok {
					actErr = r.deps.Actuator.TapKey(ctx, k, m)
				} else {
					actErr = fmt.Errorf("unknown key %q", key)
				}
				if actErr != nil {
					break
				}
				sleepCtx(ctx, 300*time.Millisecond)
			}
			if actErr == nil {
				sleepCtx(ctx, 250*time.Millisecond)
				if actErr = r.deps.Actuator.TypeText(ctx, text); actErr == nil {
					if enter, _ := params["enter"].(bool); enter {
						actErr = r.deps.Actuator.TapKey(ctx, "enter", nil)
					}
				}
			}
		} else if key, _ := params["key"].(string); key != "" {
			// A way that opens a field with a key (Ctrl+Shift+N), then types:
			// ensure the target window has keyboard focus before sending the key!
			r.ensureFocused(ctx, inst)
			if k, m, ok := normalizeKey(strings.TrimPrefix(key, "+")); ok {
				actErr = r.deps.Actuator.TapKey(ctx, k, m)
			} else {
				actErr = fmt.Errorf("unknown key %q", key)
			}
			if actErr == nil {
				sleepCtx(ctx, 350*time.Millisecond)
				if actErr = r.deps.Actuator.TypeText(ctx, text); actErr == nil {
					if enter, _ := params["enter"].(bool); enter {
						actErr = r.deps.Actuator.TapKey(ctx, "enter", nil)
					}
				}
			}
		} else if err := r.deps.Actuator.Click(ctx, cx, cy); err == nil {
			if actErr = r.deps.Actuator.TypeText(ctx, text); actErr == nil {
				if enter, _ := params["enter"].(bool); enter {
					actErr = r.deps.Actuator.TapKey(ctx, "enter", nil) // a command: run it
				}
			}
		} else {
			actErr = err
		}
		payload = map[string]interface{}{"action": "printString", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}, "inputString": text}
	case "act.key":
		key, _ := params["key"].(string)
		var mods []string
		if k, m, ok := normalizeKey(key); ok {
			// A way may name a combination ("ctrl+q", "alt+f4") or a bare key
			// ("delete"; older data may spell it "+delete").
			key, mods = k, m
		} else {
			key = strings.TrimPrefix(key, "+")
		}
		if key == "" {
			key, _ = res.Params["key"].(string)
		}
		if m, ok := params["mods"].([]string); ok && len(mods) == 0 {
			mods = m
		}
		if m, ok := res.Params["mods"].([]string); ok && len(mods) == 0 {
			mods = m
		}
		if key == "" {
			actErr = fmt.Errorf("no key was named")
		} else {
			// Keys go to whichever window has focus: focus the target window
			// first when acting on a specific window/program (skip Escape on
			// menus/dialogs or bare display key taps).
			if key != "esc" {
				r.ensureFocused(ctx, inst)
			}
			actErr = r.deps.Actuator.TapKey(ctx, key, mods)
		}
		payload = map[string]interface{}{"action": "keyTap", "actionSequenceId": 3, "keyTapString": strings.Join(append(mods, key), "+")}
	case "act.wait":
		payload = map[string]interface{}{"action": "wait", "actionSequenceId": 3, "duration": 0.3}
		if ms := intParam(res.Params, "ms"); ms > 0 {
			// Wait as long as the request asked, in small steps so a cancel
			// is seen at once. The wait is the goal: nothing on screen has to
			// change for it to be done.
			end := time.Now().Add(time.Duration(ms) * time.Millisecond)
			for time.Now().Before(end) && ctx.Err() == nil {
				sleepCtx(ctx, min(250*time.Millisecond, time.Until(end)))
			}
			if ctx.Err() == nil {
				waitedMs = ms
				payload["duration"] = float64(ms) / 1000.0
			}
		} else {
			sleepCtx(ctx, 300*time.Millisecond)
		}
	default:
		actErr = r.deps.Actuator.Click(ctx, cx, cy)
		if actErr == nil && inst != nil && !inst.Rect.Empty() {
			r.s.Memory().SetFact("focused.rect", inst.ConceptID, inst.Rect, 0.9, "action", 30*time.Second)
		}
		payload = map[string]interface{}{"action": "mouseClickLeft", "actionSequenceId": 3, "coordinates": map[string]int{"x": cx, "y": cy}}
	}
	r.reportAction(3, payload)
	if payload["keyTapString"] != nil {
		desc := fmt.Sprintf("%s: %s", plan.Goal, payload["keyTapString"])
		r.event("act", inst.ConceptID, "", desc)
		r.s.Memory().RecordAction(inst.ConceptID, inst.ConceptName, desc)
	} else if plan.Primitive == "act.run" {
		desc := fmt.Sprintf("%s: %s", plan.Goal, payload["inputString"])
		r.event("act", inst.ConceptID, "", desc)
		r.s.Memory().RecordAction(inst.ConceptID, inst.ConceptName, desc)
	} else {
		desc := fmt.Sprintf("%s: %s at (%d,%d)", plan.Goal, plan.Primitive, cx, cy)
		if dragDesc != "" {
			desc = dragDesc
		}
		r.event("act", inst.ConceptID, "", desc)
		r.s.Memory().RecordAction(inst.ConceptID, inst.ConceptName, desc)
	}
	if actErr == nil && plan.Params["thenClick"] == "fm.new-folder-entry" {
		// A second click follows the first: the entry its menu offers (the
		// context menu's Create Folder), found by its name, where it opened.
		sleepCtx(ctx, 700*time.Millisecond)
		if obs := r.observe(ctx, false, actStart); obs != nil && ctx.Err() == nil {
			if entry := r.recognize(ctx, "fm.new-folder-entry"); entry != nil && r.deps.Actuator != nil {
				ex, ey := entry.Rect.Center()
				actErr = r.deps.Actuator.Click(ctx, ex, ey)
				r.recordAction(entry.ConceptID, entry.ConceptName, fmt.Sprintf("%s: %s chosen at (%d,%d)", plan.Goal, entry.ConceptName, ex, ey))
			} else {
				actErr = fmt.Errorf("no Create Folder entry in the context menu")
			}
		}
	}
	if actErr == nil && (plan.Params["thenType"] == "name" || plan.Params["thenType"] == "password") {
		// A control that opens a name field (New Folder): the name goes in. A
		// lock screen: the desktop's password, if it has one, then confirm.
		text, _ := res.Params["name"].(string)
		if plan.Params["thenType"] == "password" {
			text = desktopPassword()
		} else if text == "" {
			text = "New Folder"
		}
		sleepCtx(ctx, 350*time.Millisecond)
		if text != "" {
			actErr = r.deps.Actuator.TypeText(ctx, text)
		}
		if actErr == nil {
			actErr = r.deps.Actuator.TapKey(ctx, "enter", nil)
		}
	}
	if actErr != nil {
		att.Outcome = "error"
		att.Note = actErr.Error()
		r.subtask(3, fmt.Sprintf("%s failed: %v", plan.Goal, actErr), false, nil)
		return false, att
	}
	actDur := time.Since(actStart)
	r.subtask(3, fmt.Sprintf("%s done in %s", plan.Primitive, actDur.Round(time.Millisecond)), false, nil)
	// The expectation clock starts when the action is done: moving the mouse
	// to the target can itself take a while.
	actStart = time.Now()
	// An icon dropped on the desktop stays selected: its label is drawn white
	// on the selection colour and the letter reader can no longer read the
	// name it was dragged by. A click on the empty desktop clears the
	// selection, the way a person clicks elsewhere after moving an icon.
	if plan.Primitive == "act.drag" && r.s.graph.IsA(inst.ConceptID, "desktop.icon") {
		r.clearDesktopSelection(ctx)
	}

	exps := r.expectations(res, plan, inst)
	if typedInTerminal {
		// A command typed in a terminal is confirmed by what it is for: a
		// window when it opens a program (the normal expectations); otherwise
		// by the terminal showing the command's output — never by any change
		// (typing already changed it).
		real := exps[:0]
		for _, e := range exps {
			if e.ConceptID != "change" {
				real = append(real, e)
			}
		}
		if len(real) > 0 {
			exps = real
		} else if c, ok := r.s.graph.Get("desktop.output"); ok {
			exps = []*ExpectationState{{ConceptID: "desktop.output", ConceptName: c.Name + " after the command", Relation: "in-terminal", MinMs: 300, MaxMs: 8000, Rect: r.typedRect}}
		}
	}
	if waitedMs > 0 {
		// The wait itself is the confirmation: the requested time has passed.
		name := fmt.Sprintf("waited %s", waitLabel(waitedMs))
		e := &ExpectationState{ConceptID: "time", ConceptName: name, MinMs: 0, MaxMs: int64(waitedMs), Status: "met", ActualMs: int64(waitedMs), Posterior: 1}
		r.event("met", e.ConceptID, "time", name, e.MinMs, e.MaxMs, e.ActualMs)
		exps = []*ExpectationState{e}
	}
	exitVerified := plan.Primitive == "act.run" && plan.Params["verify"] == "exit" && !typedInTerminal
	if exitVerified {
		// The command's exit status is the confirmation: nothing to wait for.
		name := "command exited 0"
		if c, ok := r.s.graph.Get("change"); ok {
			name = c.Name + " (command exited 0)"
		}
		e := &ExpectationState{ConceptID: "change", ConceptName: name, MinMs: 0, MaxMs: 500, Status: "met", ActualMs: time.Since(actStart).Milliseconds(), Posterior: 1}
		r.event("met", e.ConceptID, "", name, e.MinMs, e.MaxMs, e.ActualMs)
		exps = []*ExpectationState{e}
	}
	r.ep.Expectations = exps
	r.setPhase(PhaseVerify)
	var names []string
	for i := range exps {
		if exps[i].Optional {
			// A dialog the way opens: expected (never an interruption), but
			// not awaited on its own — the way fills it in and confirms.
			exps[i].Status = "optional"
			names = append(names, exps[i].ConceptName+" expected")
			r.event("expect", exps[i].ConceptID, "", exps[i].ConceptName+" is expected (a dialog the way opens; not awaited on its own)", 0, 0, 0)
			continue
		}
		exps[i].Status = "waiting"
		what := exps[i].ConceptName
		if exps[i].Gone {
			what = exps[i].ConceptName + " gone"
		}
		names = append(names, fmt.Sprintf("%s in %.1f–%.1fs", what, float64(exps[i].MinMs)/1000, float64(exps[i].MaxMs)/1000))
		r.event("expect", exps[i].ConceptID, "", what, exps[i].MinMs, exps[i].MaxMs, 0)
	}
	r.subtask(4, "Verify "+strings.Join(names, ", "), true, nil)
	met := exitVerified || r.verify(ctx, res, exps, inst, actStart)
	if !met && plan.Primitive == "act.click" && r.pageClick(res, inst) {
		// The page did not change because the click started a download: the
		// file landing in the Downloads folder is the result. It is not
		// clicked again (three clicks of the same Download button would start
		// three downloads); the task succeeds with the downloaded file.
		if path, ok := newDownloadSince(actStart); ok {
			base := filepath.Base(path)
			e := &ExpectationState{ConceptID: "file", ConceptName: "downloaded file " + base, Relation: "downloaded", Status: "met", ActualMs: time.Since(actStart).Milliseconds(), Posterior: 1}
			exps = append(exps, e)
			r.ep.Expectations = exps
			r.s.Memory().SetFact("last.downloaded", "file", path, 0.95, "action", 30*time.Minute)
			r.event("met", "file", "", fmt.Sprintf("the click started a download: the file landed in Downloads: %s", base), 0, 0, e.ActualMs)
			met = true
		}
	}
	// A program that has just been installed or started for the first time
	// takes longer to put up its window than the usual look (a cold start of
	// GIMP is tens of seconds): the process is running, so the open is not a
	// miss — the window is waited for rather than trying the next way (a menu,
	// an application finder, a second launch) while the program is still
	// starting.
	openProg := res.ActOn
	if openProg == "" {
		openProg = res.ConceptID
	}
	if !met && !exitVerified && r.interrupted == nil && res.ActionID == "act.open" && r.s.graph.IsA(openProg, "program") && !r.s.graph.IsA(openProg, CWindow) && plan.Primitive == "act.run" && r.programProcessRunning(openProg) {
		r.event("explore", openProg, "", fmt.Sprintf("the %s's process is running but its window is not up yet: waiting for it (up to 45s)", res.ConceptName))
		r.subtask(4, fmt.Sprintf("Waiting for the %s window to come up", res.ConceptName), true, nil)
		if r.waitForProgramWindow(ctx, openProg, 45*time.Second) {
			met = true
			now := time.Since(actStart).Milliseconds()
			for _, e := range exps {
				if e.Status == "waiting" || e.Status == "missed" {
					e.Status = "met"
					e.ActualMs = now
					r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("%s on screen after the slow start", e.ConceptName), e.MinMs, e.MaxMs, now)
				}
			}
		}
	}
	// A pointer action after which the screen is exactly as it was (nothing
	// changed anywhere, nor inside the thing's box): the press may have been
	// taken only to focus the window. The caller retries the same action once.
	if !met && r.interrupted == nil && (plan.Primitive == "act.click" || plan.Primitive == "act.double-click" || plan.Primitive == "act.right-click") {
		if cur := r.observe(ctx, false); cur != nil && r.recogRef != nil && cur.W == r.recogRef.W && cur.H == r.recogRef.H {
			if sentinelDiff(cur, r.recogRef) == 0 && !boxChanged(cur, r.recogRef, inst.Rect.Pad(8)) {
				att.NoEffect = true
			}
		}
	}
	if !met && r.interrupted != nil {
		// Something the plan did not open appeared while waiting (a dialog,
		// a prompt): the way was not wrong — the screen changed. The attempt
		// says so; the caller looks again and retries the way in the new state.
		att.Outcome = "interrupted"
		att.Note = r.interrupted.Note
		for _, e := range exps {
			if e.Status == "waiting" {
				e.Status = "missed"
			}
		}
		r.s.Memory().RecordEvent("interrupted", r.interrupted.ConceptID, r.interrupted.Concept, r.interrupted.Note, time.Since(actStart).Milliseconds())
		return false, att
	}
	mistake := ""
	if !met && r.hostActuator && (plan.Primitive == "act.click" || plan.Primitive == "act.double-click" || plan.Primitive == "act.right-click" || plan.Primitive == "act.drag") && pointerGrabbed() {
		// Nothing on screen reacts while another client holds the pointer:
		// the click went to the holder. The stale grab is ended (a stuck
		// window manager is replaced — every window stays).
		r.event("judge", "", "", "the pointer is grabbed by another client: clicks go nowhere; ending the stale grab")
		if !releasePointerGrab(ctx, r.raw) {
			de := r.activeDE()
			r.event("recover", "", "", "the grab holds after Escape: restarting the window manager ("+de+")")
			restartWindowManager(de)
			sleepCtx(ctx, 2500*time.Millisecond)
			r.failed = nil
		}
		return false, att
	}
	if !met {
		// A miss is the expected state not being observed; a mistake is an
		// unwanted state being caused instead (the window the action was for
		// is gone: a key closed it instead of maximizing it). The mistake is
		// named, undone where the engine can, and kept in mind.
		mistake, _ = r.correctMistake(ctx, res, plan)
	}
	// A closed window is one that is gone. The expected change may have been
	// met while the window itself still stands (a confirm dialog opened, the
	// key went to the wrong place): it is looked at once more, honestly.
	if met && (res.ActionID == "act.close" || res.ActionID == "act.minimize") {
		if again := r.observe(ctx, true); again != nil {
			ref := r.actRef
			if ref == nil {
				ref = r.recogRef
			}
			// The window manager follows the closed window by its id: when
			// that id is no longer listed, the window is gone — another
			// window standing at its place (instances of one program are
			// stacked exactly there) is a different window, not the one
			// closed. Comparing the pixels is only the fallback when the
			// window's id is unknown.
			closedIDGone := false
			if len(x11WindowsOf(again)) > 0 || len(r.x11Before) > 0 {
				for _, e := range exps {
					if !e.Gone || e.WindowID == 0 || e.Status != "met" {
						continue
					}
					closedIDGone = true
					for _, w := range x11WindowsOf(again) {
						if w.ID == e.WindowID {
							closedIDGone = false
							break
						}
					}
					break
				}
			}
			if closedIDGone {
				r.event("met", res.ConceptID, "x11.windows", "the window is gone from the window manager's list; anything standing at its place is another window")
			} else {
				for _, inst2 := range r.s.NewEvaluator(again).Evaluate(ctx, res.ConceptID, 8) {
					if inst2.Identified && inst2.Rect.IoU(inst.Rect) >= 0.5 {
						// Stacked windows: the one closed revealed another at the
						// same place. Its interior is not the one that was there
						// before the action, so the window that was closed is
						// really gone — the one standing there is a different one.
						if ref != nil && ref.W == again.W && ref.H == again.H && interiorReplaced(again, ref, inst.Rect) {
							r.event("met", res.ConceptID, "", "the window closed: another window underneath (different interior) now stands at its place")
							continue
						}
						met = false
						expNote := "the " + res.ConceptName + " is still on screen after " + res.ActionName + " (a dialog may be asking for confirmation)"
						for _, e := range exps {
							e.Status = "missed"
						}
						r.event("guard", res.ConceptID, "", expNote)
						break
					}
				}
			}
		}
	}
	if met {
		att.Outcome = "met"
		for _, e := range exps {
			if e.Status == "met" {
				att.LatencyMs = e.ActualMs
				break
			}
		}
		r.s.Memory().RecordEvent("goal-met", res.ConceptID, res.ConceptName, fmt.Sprintf("%s %s confirmed", res.ActionName, res.ConceptName), att.LatencyMs)
		if res.ActionID == "act.open" && res.ConceptID != "display" {
			r.s.Memory().SetFact("last.opened", res.ConceptID, res.ConceptName, 0.95, "action", 0)
		}
		if res.ActionID == "act.create" {
			if name, _ := res.Params["name"].(string); name != "" {
				r.s.Memory().SetFact("last.created", res.ConceptID, name, 0.95, "action", 0)
			}
		}
		r.subtask(4, fmt.Sprintf("Expected %s observed after %dms", strings.Join(names, ", "), att.LatencyMs), false, nil)
	} else {
		att.Outcome = "missed"
		if r.actOnRunDialog(plan, inst) && r.deps.Actuator != nil {
			_ = r.deps.Actuator.TapKey(ctx, "esc", nil) // the run dialog stays open otherwise and accumulates text
			r.event("explore", "desktop.run-dialog", "", "run dialog dismissed after the launch was not confirmed")
		}
		var notes []string
		for _, e := range exps {
			if e.Status == "missed" {
				notes = append(notes, fmt.Sprintf("%s not confirmed within %.1fs", e.ConceptName, float64(e.MaxMs)/1000))
			}
		}
		att.Note = strings.Join(notes, "; ")
		if att.Note == "" {
			att.Note = "canceled"
		}
		if mistake != "" {
			att.Note += "; " + mistake
		}
		r.s.Memory().RecordEvent("goal-missed", res.ConceptID, res.ConceptName, att.Note, time.Since(actStart).Milliseconds())
		r.subtask(4, att.Note, false, nil)
	}
	return met, att
}

// hasExpectationRel reports whether an expectation with this relation was
// already derived (the window's own geometry expectation covers resizing).
func hasExpectationRel(exps []*ExpectationState, rel string) bool {
	for _, e := range exps {
		if e != nil && e.Relation == rel {
			return true
		}
	}
	return false
}

func intParam(params map[string]any, key string) int {
	switch v := params[key].(type) {
	case float64:
		return int(v)
	case int:
		return v
	}
	return 0
}

// expectations derives the expected consequences of the goal (or of the
// primitive that performs it) from the target concept's lineage. Without any,
// the screen must merely change.
func (r *Runner) expectations(res *Resolution, plan Plan, inst *Instance) []*ExpectationState {
	var out []*ExpectationState
	seen := map[string]bool{}
	// Downloading a file from a page: the click starts a download and the
	// file lands in the downloads folder — the file landing is what says it
	// is done (the page itself does not change). This holds for any page
	// element the click starts a download from: the page's own Download
	// button or link, a link that names a file, "download version 6.1.197".
	// Recognising the click as a download is what stops the engine clicking
	// it again and again. Some links open the page the file is listed on
	// instead (kernel.org's version link): the page changing is the other
	// outcome of the same click.
	if plan.Primitive == "act.click" && r.pageClick(res, inst) {
		return []*ExpectationState{
			{ConceptID: "file", ConceptName: "downloaded file", Relation: "downloaded", Group: "page-click", MinMs: 300, MaxMs: 180000},
			{ConceptID: res.ConceptID, ConceptName: "the page loaded", Relation: "content-changed", Group: "page-click", MinMs: 150, MaxMs: 20000},
		}
	}
	lineage := r.s.graph.Lineage(res.ConceptID)
	for _, cid := range r.s.graph.Lineage(res.ActOn) {
		if cid != res.ConceptID && !r.s.graph.IsA(res.ConceptID, cid) {
			lineage = append(lineage, cid)
		}
	}
	// Acting on a target through one of its parts (a program through its
	// window) also brings the expectations of that part.
	if plan.Scope != "" && r.s.graph.HasPartTo(res.ActOn, plan.Scope) {
		lineage = append(lineage, plan.Scope)
	}
	for _, cid := range lineage {
		for _, e := range r.s.graph.Out(cid, RelExpect) {
			after := false
			for _, a := range e.MetaStrings("after") {
				if a == res.ActionID || a == plan.Primitive {
					after = true
				}
			}
			gone := e.MetaBool("gone") || e.To == "not-exist"
			if plan.Primitive == "act.drag" && e.To == "desktop.tooltip" {
				continue // a hover shows a tooltip; a drag is judged by where the thing lands
			}
			key := e.To + "|" + fmt.Sprint(gone) + "|" + e.MetaString("spatial")
			if !after || seen[key] {
				continue
			}
			seen[key] = true
			c, _ := r.s.graph.Get(e.To)
			state := &ExpectationState{ConceptID: e.To, Relation: e.MetaString("spatial"), Group: e.MetaString("group"), Gone: gone, MinMs: int64(e.MetaFloat("minMs")), MaxMs: int64(e.MetaFloat("maxMs"))}
			if c != nil {
				state.ConceptName = c.Name
			}
			// "want" is the text the expected thing must show after the
			// action (the digit a calculator's display shows after its key):
			// the engine reads the thing's text before and after.
			state.Want = e.MetaString("want")
			state.MayHold = e.MetaBool("mayHold")
			if gone {
				state.ConceptID = res.ConceptID
				state.ConceptName = res.ConceptName
				state.Relation = ""
			}
			if state.MaxMs <= 0 {
				state.MaxMs = 3000
			}
			if state.MinMs < 0 {
				state.MinMs = 0
			}
			// Nothing is instant: the window of the look is at least as long
			// as the thing takes to appear (a menu a moment, a browser seconds).
			if dmin, dmax, ok := r.s.DurationMs(state.ConceptID); ok {
				if state.MinMs < dmin {
					state.MinMs = dmin
				}
				if state.MaxMs < dmax {
					state.MaxMs = dmax
				}
			}
			// A thing with an inner state takes time to do what it is for: the
			// result of a computation shows a moment after the keys, a page
			// loads in seconds — the window is at least as long as the purpose
			// it is made for takes (the designed-for edge carries the time).
			for _, cid := range append([]string{res.ConceptID, res.ActOn, plan.Scope}, r.s.graph.Lineage(res.ActOn)...) {
				for _, f := range r.s.graph.Out(cid, RelDesignedFor) {
					if fmin, fmax := f.MetaFloat("minMs"), f.MetaFloat("maxMs"); fmax > 0 {
						if state.MinMs < int64(fmin) {
							state.MinMs = int64(fmin)
						}
						if state.MaxMs < int64(fmax) {
							state.MaxMs = int64(fmax)
						}
					}
				}
			}
			// An expectation has to be something the screen can confirm: a
			// concept with no prober at all (a response, a request — what
			// passes between a client and a server) has no pixels of its own,
			// so waiting for it always misses while the window the action
			// opened is right there on screen ("open a browser" failed with
			// "response not confirmed" although Firefox was open). Only what
			// can be seen is awaited.
			if state.Relation == "" && !state.Gone && state.ConceptID != "change" && state.ConceptID != "time" &&
				len(r.s.graph.AnchorConcepts(state.ConceptID)) == 0 {
				r.event("expect", state.ConceptID, "", fmt.Sprintf("%s is not something the screen shows (no prober): not awaited", state.ConceptName))
				continue
			}
			out = append(out, state)
		}
	}
	// Opening a site in a browser: what confirms it is the site the browser's
	// address bar shows now — not a change of ink inside the window, where a
	// sparse page's text is a few pixels in a large (maximised) window.
	if (res.ActionID == "act.open" || res.ActionID == "act.click") && r.s.graph.IsA(res.ConceptID, "web.site") {
		dom, _ := res.Params["domain"].(string)
		if dom == "" {
			dom, _ = res.Params["url"].(string)
		}
		if dom != "" {
			kept := out[:0]
			for _, e := range out {
				if e.ConceptID == "browser.tab" && e.Relation == "content-changed" {
					continue // the address bar showing the site is the stronger test
				}
				kept = append(kept, e)
			}
			out = kept
			out = append(out, &ExpectationState{ConceptID: "web.site", ConceptName: res.ConceptName, Relation: "site-shown", Want: dom, MinMs: 250, MaxMs: 15000})
		}
	}
	if res.ActionID == "act.set" {
		// Setting a property: the value (a color, a state) must be observed
		// on the thing that was set, whatever way did it.
		property, _ := res.Params["property"].(string)
		wantHex := ""
		if v, ok := res.Params["value"].(string); ok && v != "" && v != res.ConceptID {
			if v == "random" {
				r.event("expect", res.ConceptID, "", fmt.Sprintf("the %s is given a random color: its own pixels changing color confirm it", res.ConceptName))
			} else if c, ok := r.s.graph.Get(v); ok {
				if hex, _ := c.Attributes["rgb"].(string); hex != "" {
					wantHex = hex
				}
				// A value the screen can show is looked for on the thing that
				// was set; a state, or a property name, has no pixels of its
				// own and can never be observed there — waiting for it made
				// every such request miss and retry forever. A color is
				// confirmed by the thing's own pixels changing color below.
				if property != "color" && len(r.s.graph.AnchorConcepts(v)) > 0 {
					minMs, maxMs := int64(300), int64(6000)
					if host, _ := plan.Params["host"].(bool); host {
						minMs, maxMs = 500, 8000
					}
					out = append(out, &ExpectationState{ConceptID: v, ConceptName: c.Name, Relation: "on-target", MinMs: minMs, MaxMs: maxMs})
				}
			}
		}
		if property == "color" || wantHex != "" {
			// Giving something a color (the background's especially: "change
			// background to red", "change background to random color", by
			// the desktop's own command or a settings dialog): the color
			// where the thing is has to change — and, when a named color was
			// asked for, to be that color. A host command that sets a
			// wallpaper or solid color is confirmed by the pixels of the
			// desktop itself, never by waiting for a state concept.
			minMs, maxMs := int64(200), int64(6000)
			if host, _ := plan.Params["host"].(bool); host {
				minMs, maxMs = 400, 8000
			}
			area := inst.Rect
			if isBackgroundThing(r.s.graph, res.ConceptID) || isBackgroundThing(r.s.graph, res.ActOn) {
				// The desktop's surface is the whole screen between the
				// windows: a 40 px spot of it says nothing when windows cover
				// the screen (the wallpaper changed, the spot did not).
				area = obsRectSize(r)
			}
			exp := &ExpectationState{ConceptID: res.ConceptID, ConceptName: res.ConceptName + " color changed", Relation: "color-changed", Rect: area, WantColor: wantHex, MinMs: minMs, MaxMs: maxMs}
			if v, _ := res.Params["value"].(string); v != "" && v != "random" {
				if c, ok := r.s.graph.Get(v); ok {
					exp.ConceptID = v
					exp.ConceptName = c.Name
				}
			}
			out = append(out, exp)
		}
	}
	if plan.Primitive == "act.drag" {
		if exp := r.dragExpectation(res, plan, inst); exp != nil {
			out = append(out, exp)
		}
	}
	// Opening a named program is confirmed by a window of that program: any
	// window is not it (a terminal that failed to start it, an error dialog).
	// The window manager's name for the window settles it, or the title read
	// as letters.
	if res.ActionID == "act.open" && r.s.graph.IsA(res.ActOn, "program") && res.ActOn != "program" {
		for _, e := range out {
			if e.ConceptID == CWindow && e.Relation == "" && !e.Gone {
				e.Relation = "window-of"
				e.Target = res.ActOn
				e.ConceptName = res.ConceptName + " window"
			}
		}
	}
	// Maximizing is confirmed by the window filling the screen — not by any
	// change (clicking the wrong button changes the screen too); minimizing
	// by the window no longer being shown.
	if plan.Primitive == "act.click" && plan.Target == "desktop.window-button.maximize" && res.ActionID == "act.maximize" {
		out = append(out, &ExpectationState{ConceptID: CWindow, ConceptName: res.ConceptName + " filling the screen", Relation: "fills-screen", MinMs: 200, MaxMs: 3000})
	}
	if plan.Primitive == "act.click" && plan.Target == "desktop.window-button.minimize" {
		out = append(out, &ExpectationState{ConceptID: CWindow, ConceptName: res.ConceptName, Gone: true, Hidden: true, MinMs: 100, MaxMs: 2500})
	}
	// A window the window manager knows is followed by its id: gone means that
	// id is no longer listed — a window that was merely minimized or rolled up
	// is still the same window, and a window that appeared where it was is
	// another one. The id is the anchor's (x11.windows found it) or the one
	// listed over the instance on the frame it was recognized on.
	for _, e := range out {
		if !e.Gone {
			continue
		}
		e.Hidden = e.Hidden || res.ActionID == "act.minimize"
		if inst != nil && inst.Anchor != nil {
			if id, _ := inst.Anchor.Details["id"].(uint32); id != 0 {
				e.WindowID = id
				continue
			}
		}
		if inst != nil && r.recogRef != nil {
			e.WindowID = windowActedOn(r.recogRef, inst.Rect)
		}
	}
	if plan.Primitive == "act.click" && plan.Target == "desktop.window-button.shade" && res.ActionID == "act.shade" {
		// Rolled up: the window is still there, only as high as its header.
		out = append(out, &ExpectationState{ConceptID: CWindow, ConceptName: res.ConceptName + " rolled up to its header", Relation: "header-only", MinMs: 150, MaxMs: 3000, Rect: inst.Rect})
	}
	if res.ActionID == "act.restore" {
		// Restored: the window is no longer maximized (the window manager's own
		// state says so) — clicking the maximize button again toggles nothing
		// when the window was not maximized, and that is not a restore. The
		// window is followed by its window-manager id: a restored window is
		// much smaller than the maximized rectangle, so the old rect alone
		// would not find it.
		e := &ExpectationState{ConceptID: CWindow, ConceptName: res.ConceptName + " no longer maximized", Relation: "unmaximized", MinMs: 150, MaxMs: 3000, Rect: inst.Rect}
		if inst != nil {
			if id := x11WindowIDOf(inst); id != 0 {
				e.WindowID = id
			} else if r.recogRef != nil {
				e.WindowID = windowActedOn(r.recogRef, inst.Rect)
			}
		}
		out = append(out, e)
	}
	if (plan.Goal == "act.resize" || res.ActionID == "act.resize") && !hasExpectationRel(out, "resized") {
		// Resizing is confirmed by the window's size actually changing: to the
		// requested size when one was named, otherwise smaller (or larger)
		// than before — never by "something changed".
		w, hw := intParam(res.Params, "width"), intParam(res.Params, "height")
		target := inst.Rect
		if w > 100 || hw > 80 {
			target = Rect{X0: inst.Rect.X0, Y0: inst.Rect.Y0, X1: inst.Rect.X0 + max(w, inst.Rect.W()), Y1: inst.Rect.Y0 + max(hw, inst.Rect.H())}
		}
		lower := strings.ToLower(r.deps.Context + " " + r.deps.Request)
		shrink := res.Params["direction"] == "smaller" || (w == 0 && hw == 0 && strings.Contains(lower, "smaller"))
		out = append(out, &ExpectationState{ConceptID: CWindow, ConceptName: res.ConceptName + " resized", Relation: "resized", Rect: target, MinMs: 200, MaxMs: 3000, Posterior: boolF(shrink)})
	}
	if plan.Primitive == "act.move" && len(out) == 0 {
		aboutCursor := r.s.graph.IsA(res.ActOn, "desktop.cursor")
		for _, w := range res.Tokens {
			if w == "mouse" || w == "cursor" || w == "pointer" {
				aboutCursor = true
			}
		}
		if aboutCursor {
			if c, ok := r.s.graph.Get("desktop.cursor"); ok {
				out = append(out, &ExpectationState{ConceptID: "desktop.cursor", ConceptName: c.Name + " at " + res.ConceptName, Relation: "cursor-on-acted", MinMs: 0, MaxMs: 1000})
			}
		} else if exp := r.dragExpectation(res, plan, inst); exp != nil {
			// Moving the cursor is not moving the window: what must be seen
			// is the thing where the request wanted it.
			exp.MinMs, exp.MaxMs = 200, 2500
			out = append(out, exp)
		}
	}
	if len(out) == 0 {
		if c, ok := r.s.graph.Get("change"); ok {
			out = append(out, &ExpectationState{ConceptID: "change", ConceptName: c.Name, MinMs: 50, MaxMs: 1500})
		}
	}
	// A way that opens a dialog says so (meta "expect" on its means edge: the
	// dialog concept). The dialog is expected — not an interruption to
	// dismiss (interrupt.go) — and it is not awaited on its own: the way
	// goes on to fill it in, confirm it, and the outcome is verified.
	for _, dlg := range planExpectedDialogs(plan) {
		name := "dialog"
		if c, ok := r.s.graph.Get(dlg); ok && c.Name != "" {
			name = c.Name
		}
		out = append(out, &ExpectationState{ConceptID: dlg, ConceptName: name, Group: planExpectGroup(plan), Optional: true, Status: "optional"})
	}
	return out
}

// planExpectedDialogs lists the dialog concepts a way declared it opens: the
// meta "expect" on its means edge (one concept id or a list of them).
func planExpectedDialogs(plan Plan) []string {
	v, ok := plan.Params["expect"]
	if !ok || v == nil {
		return nil
	}
	var out []string
	add := func(s string) {
		if s = strings.TrimSpace(s); s != "" {
			out = append(out, s)
		}
	}
	switch x := v.(type) {
	case string:
		for _, p := range strings.Split(x, ",") {
			add(p)
		}
	case []string:
		for _, s := range x {
			add(s)
		}
	case []any:
		for _, s := range x {
			if ss, ok := s.(string); ok {
				add(ss)
			}
		}
	}
	return out
}

// planExpectGroup is the group a way's expected dialog belongs to ("dialog"
// unless the way said otherwise): expectations of one group are alternatives.
func planExpectGroup(plan Plan) string {
	if g, _ := plan.Params["expectGroup"].(string); g != "" {
		return g
	}
	return "dialog"
}

// verify watches the screen until every expectation is met or its time
// window ends. It does not re-probe the whole screen: the sentinel keeps
// sampling in the background, each poll looks only where the expected
// concept is supposed to appear, and a sequential test inside the prober
// decides how much confirmation is enough.
func (r *Runner) verify(ctx context.Context, res *Resolution, exps []*ExpectationState, inst *Instance, actStart time.Time) bool {
	poll := r.deps.PollBase
	var prevFrame *Observation // the frame of the previous look (a page still loading changes)
	// The last observation whose expectations were evaluated: while the
	// screen does not change, evaluating it again would only repeat the
	// same probers (they are the expensive part of a poll) for the same
	// answer. A time gate (an expectation's MinMs) coming due still counts.
	var lastEval *Observation
	var lastEvalHint Rect
	var lastEvalElapsed time.Duration
	for {
		meetAlternatives(exps)
		pending := pendingExpectations(exps)
		{
			var st []string
			for _, e := range exps {
				st = append(st, e.ConceptID+":"+e.Status)
			}
		}
		if len(pending) == 0 {
			return allMet(exps)
		}
		if ctx.Err() != nil {
			for _, e := range pending {
				e.Status = "missed"
			}
			return false
		}
		elapsed := time.Since(actStart)
		deadline := time.Duration(math.MaxInt64)
		for _, e := range pending {
			if d := scaledWait(e.MaxMs); d < deadline {
				deadline = d
			}
		}
		if elapsed >= deadline {
			for _, e := range pending {
				if scaledWait(e.MaxMs) <= elapsed {
					e.Status = "missed"
					r.event("missed", e.ConceptID, "", fmt.Sprintf("%s not seen within %.1fs", e.ConceptName, float64(e.MaxMs)/1000), e.MinMs, e.MaxMs, elapsed.Milliseconds())
				}
			}
			continue
		}
		// Where to look: the area around the acted instance where the
		// expectation is supposed to show up (below a button for a menu).
		// Every place the expected thing may show up in (above a bottom
		// panel, below a top one, near) — the union, so the look for it is
		// not narrowed to the first alternative.
		var hint Rect
		for _, e := range pending {
			if h := expectedArea(e.Relation, inst.Rect, obsRectSize(r)); !h.Empty() {
				if hint.Empty() {
					hint = h
				} else {
					hint = Rect{X0: min(hint.X0, h.X0), Y0: min(hint.Y0, h.Y0), X1: max(hint.X1, h.X1), Y1: max(hint.Y1, h.Y1)}
				}
			}
		}
		sleep := min(poll, deadline-elapsed)
		if !sleepCtx(ctx, sleep) {
			for _, e := range pending {
				e.Status = "missed"
			}
			return false
		}
		poll = min(time.Duration(float64(poll)*1.5), r.deps.PollMax)
		obs := r.observe(ctx, false, actStart)
		if obs == nil {
			return false
		}
		obs.Hint = hint
		prevLook := prevFrame
		prevFrame = obs
		if lastEval != nil && hint == lastEvalHint && obs.HasSamePixels(lastEval) && !minMsCrossed(pending, lastEvalElapsed, elapsed) && !settling(pending) {
			// The frame did not change: the answer cannot either — unless what
			// was waited for is the change to stop (a page that finished
			// loading). A menu's confirmation is a sequential test over
			// random samples of the frame, so an unchanged frame is probed
			// once more a second later: one unlucky look must not leave the
			// menu unconfirmed for the whole window.
			if menuExpectationPending(pending) && elapsed-lastEvalElapsed >= time.Second {
				obs.Rerun("pixel.menu")
				obs.Rerun("pixel.popup")
			} else {
				continue
			}
		}
		// Something the plan did not open may have appeared while waiting: an
		// error dialog, a confirmation prompt, a notification. It is recognized
		// as such, recorded, dismissed with Escape (never its own buttons), and
		// the wait is abandoned so the caller re-reads the screen and re-plans.
		if itr := r.detectInterruption(ctx, obs, exps); itr != nil {
			r.event("interrupt", itr.ConceptID, itr.Source, itr.Note)
			r.s.Memory().RecordEvent("interrupt", itr.ConceptID, itr.Concept, itr.Note, 0)
			r.s.Memory().SetFact("interrupt.last", itr.ConceptID, itr.Note, 0.8, "guard", 2*time.Minute)
			// An unexpected dialog is not the result that was waited for: the
			// weak "change" expectation is not met by it.
			for _, e := range pendingExpectations(exps) {
				if e.ConceptID == "change" {
					e.Status = "missed"
				}
			}
			r.interrupted = itr
			if !r.interruptDismissed {
				r.interruptDismissed = true
				if r.dismissInterruption(ctx, itr) {
					r.event("recover", itr.ConceptID, "", "the unexpected dialog was dismissed with Escape; the screen is looked at again")
					continue
				}
				r.event("recover", itr.ConceptID, "", "the unexpected dialog did not go away with Escape")
			}
			for _, e := range pendingExpectations(exps) {
				if e.Status == "waiting" {
					e.Status = "missed"
				}
			}
			return false
		}
		// Publish the layer facts on the verification frame too: a covered
		// dialog is still present, a menu over a working area is still an
		// overlay, and a tab content replacement is not a new window.
		obs.RefreshLayers(r.s)
		ev := r.s.NewEvaluator(obs)
		for pass := 0; pass < 2; pass++ {
			if pass == 1 {
				// The places the thing was looked for were a focus, not a
				// limit: when nothing turned up there, the whole screen is
				// looked at once more (the thing may open somewhere else).
				if hint.Empty() || len(pendingExpectations(exps)) == 0 {
					break
				}
				obs.Hint = Rect{}
				for _, pid := range []string{"pixel.menu", "pixel.popup", "pixel.frame", "pixel.cover", "pixel.delta-window", "pixel.regions"} {
					obs.Rerun(pid)
				}
				ev = r.s.NewEvaluator(obs)
				pending = pendingExpectations(exps)
				r.event("explore", "", "", "not seen where it was expected: looking over the whole screen")
			}
			for _, e := range pending {
				if e.Relation == "window-of" {
					// A window of the program itself: the window manager's entry
					// names the program (title, class or instance) and the window
					// is new (it was not on screen before the action).
					ws := x11WindowsOf(obs)
					for _, w := range ws {
						if !w.app() || w.Minimized || w.Width <= 0 {
							continue
						}
						if !r.windowNamesProgram(w, e.Target) {
							continue
						}
						if r.windowExistedBefore(w) {
							// Opening a file in an editor that is already open
							// reuses its window (Mousepad opens another tab):
							// the title now names the file that was opened.
							if base := openedFileBase(res); base != "" && strings.Contains(strings.ToLower(w.Title), strings.ToLower(base)) {
								e.Status = "met"
								e.ActualMs = time.Since(actStart).Milliseconds()
								e.Posterior = 0.9
								e.Rect = w.rect()
								r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("the editor window %q shows the file opened", w.Title), e.MinMs, e.MaxMs, e.ActualMs)
								break
							}
							continue
						}
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 0.9
						e.Rect = w.rect()
						r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("a window of the %s: %q (%s)", shortName(e.Target), w.Title, w.Class), e.MinMs, e.MaxMs, e.ActualMs)
						break
					}
					if e.Status == "met" || len(ws) > 0 {
						continue // the window manager names the windows; none of them is the program's
					}
					// No window manager list names the windows (a bare X
					// server without a window manager, a synthetic screen):
					// a new window the pixels identify is all there is, and
					// it confirms the open.
					r.event("explore", e.ConceptID, "", "no window manager list to name the window: confirmed from the pixels if a new window appears")
				}
				if e.Relation == "downloaded" {
					// A downloaded file: a new file in the downloads folder whose
					// size has stopped growing (the browser writes it as it comes).
					if path, ok := newDownloadSince(actStart); ok {
						base := filepath.Base(path)
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						e.ConceptName = "downloaded file " + base
						r.s.Memory().SetFact("last.downloaded", "file", path, 0.95, "action", 30*time.Minute)
						r.event("met", e.ConceptID, "", fmt.Sprintf("the file landed in Downloads: %s", base), e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.Relation == "unmaximized" {
					for _, w := range x11WindowsOf(obs) {
						if !w.app() || w.Minimized {
							continue
						}
						// The window that was maximized is the one whose state
						// matters: by the window manager's id when known (a
						// restored window is much smaller than its maximized
						// rectangle, so the old rect cannot be the test).
						if e.WindowID != 0 && w.ID != e.WindowID {
							continue
						}
						wr := w.rect()
						if e.WindowID == 0 && wr.Intersection(e.Rect).Area()*10 < e.Rect.Area()*3 {
							continue
						}
						if !w.Maximized && !w.Shaded && !w.Fullscreen {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("the window is restored (%dx%d, not maximized)", wr.W(), wr.H()), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					continue
				}
				if e.Relation == "header-only" {
					// The window (or what the window manager lists there) is now
					// only as high as a header, and its top is where it was.
					for _, w := range x11WindowsOf(obs) {
						wr := w.rect()
						if w.app() && !w.Minimized && (w.Shaded || wr.H() <= 90) && abs64(wr.X0-e.Rect.X0) <= 40 && abs64(wr.Y0-e.Rect.Y0) <= 40 && wr.W() >= e.Rect.W()/2 {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("the window is rolled up to its header (%dx%d)", wr.W(), wr.H()), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					continue
				}
				if e.Relation == "resized" {
					// The window that was resized now has the size it was asked
					// to be (or, when the window manager's minimum size kept it
					// larger, the size the window manager reached — said in the
					// expectation's name). It is never left maximized.
					for _, w := range x11WindowsOf(obs) {
						if !w.app() || w.Minimized {
							continue
						}
						wr := w.rect()
						if e.WindowID != 0 {
							if w.ID != e.WindowID {
								continue
							}
						} else if wr.Intersection(e.Rect).Area()*10 < e.Rect.Area()*3 {
							continue
						}
						okSize := abs64(wr.W()-e.Rect.W()) <= 32 && abs64(wr.H()-e.Rect.H()) <= 32 && !w.Maximized && !w.Fullscreen
						if okSize {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("the window is %dx%d now (was %dx%d)", wr.W(), wr.H(), inst.Rect.W(), inst.Rect.H()), e.MinMs, e.MaxMs, e.ActualMs)
						} else if w.Maximized || w.Fullscreen {
							r.event("missed", e.ConceptID, "x11.windows", "the window is still maximized after resizing", e.MinMs, e.MaxMs, time.Since(actStart).Milliseconds())
						}
						break
					}
					continue
				}
				if e.Gone && e.WindowID != 0 {
					// Gone is judged by the window's id when it is known: the window
					// manager no longer lists it (a minimized or rolled-up window is
					// still listed — not gone, unless hiding it was the point).
					ws := x11WindowsOf(obs)
					if len(ws) > 0 {
						listed, minimized := false, false
						for _, w := range ws {
							if w.ID == e.WindowID {
								listed, minimized = true, w.Minimized
							}
						}
						if !listed || (e.Hidden && minimized) {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							note := "the window manager no longer lists the window"
							if listed {
								note = "the window manager lists the window as hidden (minimized)"
							}
							r.event("met", e.ConceptID, "x11.windows", note, e.MinMs, e.MaxMs, e.ActualMs)
						}
					}
					continue
				}
				if e.Gone && inst != nil && inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
					// A window the window manager listed is gone when the window
					// manager no longer shows a window there.
					if !x11WindowAt(obs, inst.Rect) {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "x11.windows", "the window manager no longer lists the window", e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.Relation == "browser-changed" {
					// The browser's tab strip, toolbar or page changed: a new tab
					// appears in the strip, back and forward show another page.
					ref := r.actRef
					if ref == nil {
						ref = r.recogRef
					}
					box := inst.Rect
					if box.Area() < obs.W*obs.H/8 {
						for _, w := range x11WindowsOf(obs) {
							if w.app() && !w.OverrideRedirect && w.rect().Pad(2).ContainsRect(box) {
								box = w.rect()
								break
							}
						}
					}
					if ok, why := browserChanged(obs, ref, box); ok {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 0.9
						r.event("met", e.ConceptID, "", why, e.MinMs, e.MaxMs, e.ActualMs)
						r.subtask(4, fmt.Sprintf("The browser changed: %s", why), false, nil)
					}
					continue
				}
				if e.Relation == "site-shown" {
					// The site the request named is what the browser's address
					// bar shows now: its text is the site's address. The page
					// itself must have loaded, not only the address typed: the
					// page area differs from the frame before the action (a
					// loaded page, not the old one) and it stopped changing
					// since the previous look (nothing is left to load: the
					// loading indicator is gone).
					if e.Want != "" {
						_ = r.s.ensureEvidence(ctx, obs, "web.site", 0)
						shown, shownRect := "", Rect{}
						for _, ev2 := range obs.Evidence("web.site") {
							if v := ev2.DetailString("site"); v != "" && siteShownMatches(v, e.Want) {
								shown, shownRect = v, ev2.Rect
								break
							}
						}
						if shown != "" {
							page := browserPageArea(obs, shownRect)
							ref := r.actRef
							if ref == nil {
								ref = r.recogRef
							}
							// The page is loaded when it changed since before the
							// action — or when the browser already showed this
							// site before the action (the site was open already;
							// nothing had to load).
							already := false
							if r.recogRef != nil {
								for _, ev0 := range r.recogRef.Evidence("web.site") {
									if siteShownMatches(ev0.DetailString("site"), e.Want) {
										already = true
										break
									}
								}
							}
							loaded := already || (ref != nil && pageLoadedSince(obs, ref, page))
							settled := prevLook == nil || pageSettled(obs, prevLook, page)
							// A page that keeps animating (a slideshow, a video
							// on videolan.org) never settles: once the address
							// bar has shown the site for a few seconds and the
							// page has loaded, the site is open — the loading
							// indicator is gone long before the animation ends.
							if loaded && !settled && r.siteShownFor(shown, e.Want) >= 5*time.Second {
								settled = true
								r.event("explore", e.ConceptID, "", fmt.Sprintf("the address bar has shown %q for 5s and the page is loaded: its changing pixels are the page's own animation", shown))
							}
							if loaded && settled {
								e.Status = "met"
								e.ActualMs = time.Since(actStart).Milliseconds()
								e.Posterior = 0.9
								r.event("met", e.ConceptID, "", fmt.Sprintf("the address bar shows %q and the page has loaded: the site is open", shown), e.MinMs, e.MaxMs, e.ActualMs)
								r.subtask(4, fmt.Sprintf("The browser shows %s (the address bar reads %q)", e.Want, shown), false, nil)
							} else if !loaded {
								r.event("explore", e.ConceptID, "", fmt.Sprintf("the address bar reads %q but the page has not changed yet: still loading", shown), e.MinMs, e.MaxMs, time.Since(actStart).Milliseconds())
							} else {
								// The page is there and still changing: the next
								// look that shows the same pixels settles it —
								// even when that frame is otherwise unchanged
								// (an unchanged frame is what was waited for).
								e.Settling = true
								r.event("explore", e.ConceptID, "", fmt.Sprintf("the address bar reads %q and the page is still changing: still loading", shown), e.MinMs, e.MaxMs, time.Since(actStart).Milliseconds())
							}
						}
					}
					continue
				}
				if e.Relation == "content-changed" && e.Want == "" && !r.s.graph.IsA(e.ConceptID, "desktop.display-area") {
					// The thing's inner state shows: the ink inside its box
					// differs from the frame taken right before the action. A
					// part's change (a digit button pressed) shows in the
					// window that holds it.
					ref := r.actRef
					if ref == nil {
						ref = r.recogRef
					}
					box := inst.Rect
					if inst.Rect.Area() < obs.W*obs.H/8 {
						for _, w := range x11WindowsOf(obs) {
							if w.app() && !w.OverrideRedirect && w.rect().Pad(2).ContainsRect(inst.Rect) {
								box = w.rect()
								break
							}
						}
					}
					if e.ConceptID == "desktop.display-area" && box == inst.Rect {
						for _, w := range x11WindowsOf(obs) {
							if w.app() && !w.OverrideRedirect && w.rect().Pad(2).ContainsRect(inst.Rect) {
								box = w.rect()
								break
							}
						}
					}
					if e.ConceptID == "desktop.display-area" {
						// The display is the upper part of the calculator's
						// window (below its header, above the pad): what
						// changed there is what the key did. A digit replacing
						// a digit changes few pixels, so the look is dense.
						top := Rect{X0: box.X0 + 12, Y0: box.Y0 + 40, X1: box.X1 - 12, Y1: box.Y0 + max(60, box.H()*45/100)}.Clamp(obs.W, obs.H)
						changedPx := 0
						for y := top.Y0; y < top.Y1; y += 2 {
							for x := top.X0; x < top.X1; x += 2 {
								if dist(obs.Pix[y*obs.W+x], ref.Pix[y*ref.W+x]) > 40 {
									changedPx++
								}
							}
						}
						if changedPx >= 12 {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							r.event("met", e.ConceptID, "", fmt.Sprintf("the display changed (%d changed samples in its area)", changedPx), e.MinMs, e.MaxMs, e.ActualMs)
						}
						continue
					}
					if r.s.graph.IsA(e.ConceptID, "editor.state") || e.ConceptID == "editor.document" {
						// The document's text is small next to the window around
						// it: a sparse sample of the whole window misses a line
						// of typed text, so the document band is compared densely.
						var ww x11Window
						for _, w := range x11WindowsOf(obs) {
							if w.app() && !w.OverrideRedirect && w.rect().Pad(2).ContainsRect(inst.Rect) {
								ww = w
								break
							}
						}
						if ww.Width == 0 {
							ww = x11Window{X: box.X0, Y: box.Y0, Width: box.W(), Height: box.H()}
						}
						cur, hasCur := r.deps.Cursor()
						changed := editorInkChanged(ref, obs, editorBodyBand(ww), cur, hasCur)
						if changed >= 30 {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							r.event("met", e.ConceptID, "", fmt.Sprintf("the document's text area changed (%d samples)", changed), e.MinMs, e.MaxMs, e.ActualMs)
						}
						continue
					}
					if (e.ConceptID == "web.page" || r.s.graph.IsA(e.ConceptID, "web.page.element") || r.s.graph.IsA(inst.ConceptID, "web.page.element")) && ref != nil {
						// A page element's click shows in the page the way a
						// page load does: a menu opens under a navigation item,
						// another page loads, a tab of the page switches. That
						// is a few per mille of the page's pixels — a hover's
						// highlight is far less — so the page's area is compared
						// with the frame before the action as a load is.
						if page := browserPageArea(obs, inst.Rect); page.W() >= 100 && page.H() >= 60 && pageLoadedSince(obs, ref, page) {
							// A click that started a download changes the page
							// too (the download bar at its bottom): the file
							// landing in Downloads is the outcome, not a page
							// load — say so and succeed once with the file. A
							// click known to be a download (the Download
							// button, a file link) waits for the file.
							if res.ActionID == "act.click" || res.ActionID == "act.download" {
								if path, ok := newDownloadSince(actStart); ok {
									base := filepath.Base(path)
									e.Status = "met"
									e.ActualMs = time.Since(actStart).Milliseconds()
									e.Posterior = 1
									e.ConceptName = "downloaded file " + base
									r.s.Memory().SetFact("last.downloaded", "file", path, 0.95, "action", 30*time.Minute)
									r.event("met", e.ConceptID, "", fmt.Sprintf("the click started a download: the file landed in Downloads: %s", base), e.MinMs, e.MaxMs, e.ActualMs)
									continue
								}
								if r.isPageDownload(res, inst) {
									continue
								}
							}
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							r.event("met", e.ConceptID, "", "the page reacted to the click: its area changed since before the action (a menu opened or another page loaded)", e.MinMs, e.MaxMs, e.ActualMs)
							continue
						}
					}
					before, after := textInk(ref, box), textInk(obs, box)
					changed := regionChanged(obs, ref, box)
					if changed || abs64(int(after*1000)-int(before*1000)) >= 15 && (after > 0.002 || before > 0.002) {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", fmt.Sprintf("inside the box: %.2f%% ink before, %.2f%% after", before*100, after*100), e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if (e.Relation == "content-changed" || e.Want != "") && r.s.graph.IsA(e.ConceptID, "desktop.display-area") {
					// A thing whose text is the state of what was acted on (a
					// calculator's display): its text is read before the action
					// and after; what the concept space says it must show
					// (Want) has to be in it, and it has to have changed. The
					// display's box is looked for on this poll frame (a poll
					// carries no pixel evidence until asked).
					if len(obs.Evidence("calc.display")) == 0 && len(obs.Evidence("desktop.display-area")) == 0 {
						r.ensureCalcDisplay(ctx, obs)
					}
					area, ok := displayAreaOf(obs, inst)
					if !ok {
						continue
					}
					ref := r.actRef
					if ref == nil {
						ref = r.recogRef
					}
					beforeText, afterText := readDisplay(ref, area), readDisplay(obs, area)
					met, why := false, ""
					switch {
					case e.Want != "" && afterText != beforeText && strings.Contains(afterText, e.Want):
						met, why = true, fmt.Sprintf("%s reads %q after the action (%q before)", e.ConceptName, afterText, beforeText)
					case e.Want != "":
						why = fmt.Sprintf("%s reads %q, not %q", e.ConceptName, afterText, e.Want)
					case afterText != beforeText:
						met, why = true, fmt.Sprintf("%s reads %q after the action (%q before)", e.ConceptName, afterText, beforeText)
					case e.MayHold && afterText != "":
						met, why = true, fmt.Sprintf("%s still reads %q (the key holds the number until the next digit)", e.ConceptName, afterText)
					default:
						why = fmt.Sprintf("%s still reads %q", e.ConceptName, afterText)
					}
					if met {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", why, e.MinMs, e.MaxMs, e.ActualMs)
					} else if e.Polls%4 == 3 {
						r.event("explore", e.ConceptID, "", why)
					}
					continue
				}
				if e.Relation == "content-cleared" {
					// Cleared: the text the thing showed is gone except a prompt line —
					// fewer text lines than before the action, two at most.
					// Before: probed inside the thing's box on the frame taken right
					// before the action; after: the same box now.
					ref := r.actRef
					if ref == nil {
						ref = r.recogRef
					}
					before, after := textInk(ref, inst.Rect), textInk(obs, inst.Rect)
					if after <= 0.003 || after*4 <= before {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", fmt.Sprintf("entropy inside the box: %.1f%% ink before the action, %.2f%% after", before*100, after*100), e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.Relation == "in-terminal" {
					if r.typedRef != nil && regionChanged(obs, r.typedRef, e.Rect) {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", "the terminal shows the command's output", e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.ConceptID == "change" {
					// "Something changed" is the weakest expectation there is.
					// The change that was meant is inside the thing acted on;
					// a change elsewhere only counts when it is a large one
					// (a window, a menu, a dialog opening) — not the clock
					// ticking or a cursor blinking. A small change inside a
					// window (a few words in a text editor reverted by undo)
					// is found by the finer sampling.
					met := rectChanged(obs, inst.Rect) || rectChangedFinely(obs, inst.Rect)
					why := "the thing acted on changed"
					if !met {
						if box, changed, total := sentinelChange(obs); total > 0 && changed >= 18 {
							met = true
							why = fmt.Sprintf("the screen changed in a large area (%d cells at %v)", changed, box)
						}
					}
					if met {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", why, e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.Relation == "cursor-on-acted" {
					// Moving: the cursor itself must now be on the target.
					if obs.HasCursor && inst.Rect.ContainsPoint(obs.CursorX, obs.CursorY) {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						e.Rect = Rect{X0: obs.CursorX - 8, Y0: obs.CursorY - 8, X1: obs.CursorX + 8, Y1: obs.CursorY + 8}
						r.event("met", e.ConceptID, "", fmt.Sprintf("cursor at (%d,%d)", obs.CursorX, obs.CursorY), e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				if e.Relation == "color-changed" {
					// The thing's own pixels show the color now: a color set by
					// the desktop's own command (the background's especially)
					// or picked in its settings. The area is the thing's box —
					// the whole screen for a host command over the background.
					ref := r.actRef
					if ref == nil {
						ref = r.recogRef
					}
					if ok, why := colorChangedIn(obs, ref, e.Rect, e.WantColor); ok {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.event("met", e.ConceptID, "", why, e.MinMs, e.MaxMs, e.ActualMs)
					} else if rbOK, rbWhy := r.backgroundSettingReadsBack(ctx, obs, res, e); rbOK {
						// The desktop is covered by windows: its pixels cannot show
						// the color, so the setting the command wrote is read back.
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.rememberBackgroundColor(e.WantColor)
						r.event("met", e.ConceptID, "env.settings", rbWhy, e.MinMs, e.MaxMs, e.ActualMs)
					} else if e.Polls >= 2 && e.WantColor != "" && (isBackgroundThing(r.s.graph, res.ConceptID) || isBackgroundThing(r.s.graph, res.ActOn)) &&
						screenCoveredShare(obs) >= 0.8 && r.backgroundSettingShows(ctx, e.WantColor) {
						// The desktop is covered by windows: its own pixels
						// cannot show the color — the desktop's own settings
						// holding it is the proof.
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 1
						r.rememberBackgroundColor(e.WantColor)
						r.event("met", e.ConceptID, "setting", fmt.Sprintf("the desktop background is %s: the desktop is covered by windows, its own settings hold the color", e.WantColor), e.MinMs, e.MaxMs, e.ActualMs)
					} else if e.Polls%4 == 3 && (why != "" || rbWhy != "") {
						if rbWhy != "" {
							why = why + "; " + rbWhy
						}
						r.event("explore", e.ConceptID, "", why)
					}
					continue
				}
				if e.Relation == "on-target" {
					// The value (a color) is observed on the thing that was set.
					for _, cand := range ev.Evaluate(ctx, e.ConceptID, r.s.config.MaxAnchors) {
						if !cand.Identified {
							continue
						}
						if cand.Rect.Overlaps(inst.Rect) || inst.Rect.ContainmentOf(cand.Rect) >= 0.5 || cand.Rect.ContainmentOf(inst.Rect) >= 0.5 {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = round(cand.Posterior, 3)
							e.Rect = cand.Rect
							r.ep.Chain = append(r.ep.Chain, cand.Chain...)
							r.event("met", e.ConceptID, "", fmt.Sprintf("%s observed on the %s (p=%.2f)", e.ConceptName, res.ConceptName, cand.Posterior), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					continue
				}
				if e.Relation == "fills-screen" {
					// The window manager knows a maximized window even where the
					// pixels do not (a window filling the screen has no frame to
					// see): the window that was acted on reports itself maximized.
					for _, w := range x11WindowsOf(obs) {
						if w.app() && w.Maximized && !w.Minimized && w.rect().Overlaps(inst.Rect.Pad(60)) {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = 1
							e.Rect = w.rect()
							r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("%s is maximized: the window manager reports it so (%dx%d)", e.ConceptName, w.Width, w.Height), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					if e.Status == "met" {
						continue
					}
					// A window that covers (almost) the whole screen is a
					// maximized one; a window of the desktop's color that merely
					// changed does not count, nor does the desktop itself.
					screen := obsRectSize(r)
					for _, cand := range ev.Evaluate(ctx, e.ConceptID, r.s.config.MaxAnchors) {
						if !cand.Identified || r.looksLikeMenu(ev, cand.Rect) {
							continue
						}
						if cand.Rect.Area() >= screen.Area()*85/100 && cand.Rect.W() >= screen.W()*95/100 && cand.Rect.H() >= screen.H()*85/100 {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = round(cand.Posterior, 3)
							e.Rect = cand.Rect
							r.ep.Chain = append(r.ep.Chain, cand.Chain...)
							r.event("met", e.ConceptID, "", fmt.Sprintf("%s fills the screen at (%d,%d) p=%.2f", e.ConceptName, cand.Rect.X0, cand.Rect.Y0, cand.Posterior), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					continue
				}
				if e.Relation == "at-rect" {
					// A window the window manager tracks: its whole frame is where
					// the request put it, and where the request keeps it whole
					// (inside the work area). A word or a fragment of the window
					// is not the window.
					if e.WindowID != 0 {
						for _, w := range x11WindowsOf(obs) {
							if w.ID != e.WindowID || w.Minimized {
								continue
							}
							wr := w.rect()
							ok := abs64(wr.X0-e.Rect.X0) <= geomTolerance && abs64(wr.Y0-e.Rect.Y0) <= geomTolerance
							if e.MatchSize {
								ok = ok && abs64(wr.W()-e.Rect.W()) <= 32 && abs64(wr.H()-e.Rect.H()) <= 32
							}
							if ok && e.InsideWork {
								work := desktopWorkArea(obs)
								if work.Empty() {
									work = Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
								}
								if e.Rect.W() <= work.W() && e.Rect.H() <= work.H() && !insideWork(wr, work) {
									ok = false
								}
							}
							if ok {
								e.Status = "met"
								e.ActualMs = time.Since(actStart).Milliseconds()
								e.Posterior = 1
								e.Rect = wr
								r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("%s at (%d,%d) %dx%d", e.ConceptName, wr.X0, wr.Y0, wr.W(), wr.H()), e.MinMs, e.MaxMs, e.ActualMs)
							}
							break
						}
						continue
					}
					// The window now is where it was moved to (or snapped/tiled
					// to the target edge), and actually moved from its old rect.
					for _, cand := range ev.Evaluate(ctx, e.ConceptID, r.s.config.MaxAnchors) {
						if !cand.Identified {
							continue
						}
						moved := abs64(cand.Rect.X0-inst.Rect.X0) > 25 || abs64(cand.Rect.Y0-inst.Rect.Y0) > 25
						nearTarget := cand.Rect.IoU(e.Rect) >= 0.35 ||
							(abs64(cand.Rect.X0-e.Rect.X0) <= 60 && abs64(cand.Rect.Y0-e.Rect.Y0) <= 80)
						snappedSide := moved && ((e.Rect.X0 <= 40 && cand.Rect.X0 <= 60) ||
							(e.Rect.X1 >= obs.W-40 && cand.Rect.X1 >= obs.W-60))
						if nearTarget || snappedSide {
							e.Status = "met"
							e.ActualMs = time.Since(actStart).Milliseconds()
							e.Posterior = round(cand.Posterior, 3)
							e.Rect = cand.Rect
							r.ep.Chain = append(r.ep.Chain, cand.Chain...)
							r.event("met", e.ConceptID, "", fmt.Sprintf("%s at (%d,%d) p=%.2f", e.ConceptName, cand.Rect.X0, cand.Rect.Y0, cand.Posterior), e.MinMs, e.MaxMs, e.ActualMs)
							break
						}
					}
					continue
				}
				if e.Gone {
					// The concept must have disappeared: nothing identified there
					// any more (static probers only: a change is not a menu) and
					// the pixels of the acted instance must have changed.
					obs.StaticOnly = true
					still := false
					for _, cand := range ev.Evaluate(ctx, e.ConceptID, r.s.config.MaxAnchors) {
						if cand.Identified && cand.Rect.IoU(inst.Rect) >= 0.3 {
							still = true
						}
					}
					obs.StaticOnly = false
					elapsed := time.Since(actStart)
					// The concept was identified before the action (the instance was
					// acted on) and is not identified any more: it is gone. Pixel
					// change is not required — a window of the desktop's color
					// barely changes the pixels when it closes.
					// When windows are stacked at overlapping rects, closing the
					// frontmost window reveals the one underneath at a similar
					// rect. Never false-positive on hover/focus/caret changes:
					// if X11 window list is available, trust window-count drop;
					// otherwise require the window's interior to be largely replaced.
					stackedClosed := false
					if still && (e.ConceptID == CWindow || r.s.graph.IsA(e.ConceptID, CWindow)) {
						ref := obs.DiffRef
						if ref == nil {
							ref = obs.Prev()
						}
						if ref != nil {
							nNow, nBefore := x11WindowCount(obs), x11WindowCount(ref)
							if nNow >= 0 && nBefore >= 0 {
								if nNow < nBefore {
									stackedClosed = true
								}
							} else if interiorReplaced(obs, ref, inst.Rect) {
								stackedClosed = true
							}
						}
					}
					if !still && r.occludedNotGone(obs, inst, e.ConceptID) {
						still = true
					}
					if r.actedWindowStillListed(obs, inst) {
						// The window manager still lists the acted window: it is
						// covered, not closed.
						still = true
						stackedClosed = false
					}
					if (!still || stackedClosed) && elapsed >= scaledWait(e.MinMs) {
						e.Status = "met"
						e.ActualMs = elapsed.Milliseconds()
						e.Rect = inst.Rect
						note := e.ConceptName + " gone"
						if stackedClosed {
							note = e.ConceptName + " closed (stacked window revealed)"
						}
						r.event("met", e.ConceptID, "", note, e.MinMs, e.MaxMs, e.ActualMs)
					}
					continue
				}
				candidates := ev.Evaluate(ctx, e.ConceptID, r.s.config.MaxAnchors)
				// A menu the window manager's client list omits (the
				// applications menu and its submenus are override-redirect
				// popups) is still there in the X server's own window tree:
				// its rectangle confirms the menu when the pixel probers did
				// not confirm it on this frame.
				if r.s.graph.IsA(e.ConceptID, CMenu) && !e.Gone {
					for _, mr := range x11PopupMenus(obs) {
						candidates = append(candidates, &Instance{ID: fmt.Sprintf("x11menu-%d-%d", mr.X0, mr.Y0), ConceptID: e.ConceptID, ConceptName: e.ConceptName,
							Rect: mr, Posterior: 0.95, Identified: true, EvaluatedAt: time.Now(),
							Anchor: &Evidence{ConceptID: e.ConceptID, ProberID: "x11.windows", Conf: 0.95, Rect: mr, At: time.Now(), Details: map[string]any{"popup": true, "from": "window-tree"}}})
					}
				}
				// What a way brings on screen (a program's window, a run dialog)
				// is new: windows that existed before the action do not count.
				// What an action brings on screen is new: a window it opened, a menu
				// it popped up. Structures that were there before (a tray that
				// happens to look like a menu) do not confirm anything.
				fresh := (r.s.graph.IsA(e.ConceptID, CWindow) || r.s.graph.IsA(e.ConceptID, CMenu)) && !e.Gone
				// N instances of a program may lie exactly on one another: the
				// pixels show one window whether one or three are open. The
				// window manager counts them (and the taskbar button carries
				// the count): one more window of the program than before the
				// action is the window the action opened, stacked or not.
				if fresh && r.x11Before != nil && r.s.graph.HasPartTo(res.ActOn, CWindow) && !r.s.graph.IsA(res.ActOn, CWindow) {
					count := func(ws []x11Window) int {
						n := 0
						for _, w := range ws {
							if w.app() && !w.Minimized && w.Width > 0 && r.windowNamesProgram(w, res.ActOn) {
								n++
							}
						}
						return n
					}
					before, now := count(r.x11Before), count(x11WindowsOf(obs))
					if now > before {
						e.Status = "met"
						e.ActualMs = time.Since(actStart).Milliseconds()
						e.Posterior = 0.9
						r.event("met", e.ConceptID, "x11.windows", fmt.Sprintf("the window manager lists %d window(s) of the program now, %d before (%d lie exactly on another)", now, before, now-min(before, 1)), e.MinMs, e.MaxMs, e.ActualMs)
						continue
					}
				}
				if fresh && e.Polls < 2 {
					var desc []string
					for _, c := range candidates {
						desc = append(desc, fmt.Sprintf("%+v p=%.2f id=%v menu=%v before=%v", c.Rect, c.Posterior, c.Identified, r.looksLikeMenu(ev, c.Rect), r.existedBefore(c.Rect)))
					}
					logf("verify window: %d candidates %s", len(candidates), strings.Join(desc, " | "))
				}
				for _, cand := range candidates {
					if !cand.Identified {
						continue
					}
					if e.Relation != "" && spatialConf(e.Relation, cand.Rect, inst.Rect) < 0.5 {
						continue
					}
					if fresh && r.existedBefore(cand.Rect) {
						continue
					}
					if fresh && r.s.graph.IsA(e.ConceptID, CWindow) && !r.s.graph.IsA(e.ConceptID, CMenu) && r.looksLikeMenu(ev, cand.Rect) {
						continue // a submenu that opened is not the program's window
					}
					e.Status = "met"
					e.ActualMs = time.Since(actStart).Milliseconds()
					e.Posterior = round(cand.Posterior, 3)
					e.Rect = cand.Rect
					// How much probing confirmed it (the sequential test of
					// whichever prober saw it, on any candidate).
					for _, other := range candidates {
						for _, item := range other.Chain {
							for _, evd := range item.Evidence {
								if tv, ok := evd.Details["test"].(TestView); ok {
									tvCopy := tv
									e.Test = &tvCopy
								}
							}
						}
					}
					r.ep.Chain = append(r.ep.Chain, cand.Chain...)
					r.event("met", e.ConceptID, "", fmt.Sprintf("%s at (%d,%d) p=%.2f", e.ConceptName, cand.Rect.X0, cand.Rect.Y0, cand.Posterior), e.MinMs, e.MaxMs, e.ActualMs)
					break
				}
			}
			for _, e := range pending {
				e.Polls++
			}
			r.ep.Frame = infoOf(obs)
			r.emit(false)
		}
		lastEval, lastEvalHint, lastEvalElapsed = obs, hint, elapsed
	}
}

// menuExpectationPending reports whether any pending expectation is about a
// menu surface (the applications menu, a submenu): its confirmation is a
// sequential test of changed pixels, worth repeating on an unchanged frame.
func menuExpectationPending(exps []*ExpectationState) bool {
	for _, e := range exps {
		if e != nil && (e.ConceptID == CMenu || e.ConceptID == "desktop.applications-menu") {
			return true
		}
	}
	return false
}

// minMsCrossed reports whether any pending expectation's MinMs gate came due
// between the last evaluation and now (the screen did not change, but an
// expectation that waits for a minimum time may be met now).
func minMsCrossed(pending []*ExpectationState, from, to time.Duration) bool {
	for _, e := range pending {
		gate := scaledWait(e.MinMs)
		if gate > from && gate <= to {
			return true
		}
	}
	return false
}

// looksLikeMenu reports whether a window candidate is a menu (a submenu
// that opened where the entry was): a menu has no header of its own and is
// recognized as one by the menu probers.
func (r *Runner) looksLikeMenu(ev *Evaluator, rect Rect) bool {
	// A large application window (e.g. file manager, terminal, browser) is not
	// a context menu or submenu, even if its body contains regular text lines.
	if rect.W() >= 480 && rect.H() >= 360 {
		return false
	}
	for _, m := range ev.Evaluate(context.Background(), CMenu, 12) {
		if !m.Identified {
			continue
		}
		// The thing must BE the menu, not merely hold a menu-shaped part
		// (a window's list of settings rows looks like a menu's lines).
		if m.Rect.IoU(rect) >= 0.5 || m.Rect.ContainmentOf(rect) >= 0.7 {
			return true
		}
	}
	return false
}

// restoreIfMaximized takes a window out of a maximized state before it is
// dragged: a maximized window has nowhere to go, and dragging it would
// only un-maximize it somewhere unintended. The desktop's own way of
// toggling maximization (its maximize button) is used, then the window is
// looked at again.
func (r *Runner) restoreIfMaximized(ctx context.Context, res *Resolution, inst *Instance) *Instance {
	if inst == nil {
		return nil
	}
	screen := obsRectSize(r)
	// A window the window manager lists: its maximized state is its own
	// (`_NET_WM_STATE_MAXIMIZED_*`), and it is taken out of it through the
	// window manager — never by clicking a "maximize" button found on the
	// pixels, which on another theme can be the close button.
	if obs := r.actionObservation(); obs != nil {
		if w := r.x11WindowFor(obs, inst); w != nil {
			inst = windowInstanceOn(inst, *w)
			if !w.Maximized && !w.Fullscreen && w.rect().Area() < screen.Area()*85/100 {
				return inst
			}
			if r.deps.Actuator != nil {
				r.event("reach", CWindow, "x11.windows", "the window fills the screen: its maximized state is removed through the window manager so it can be moved")
				if err := r.deps.Actuator.RunSync(ctx, unmaximizeCommand(w.ID, w.Fullscreen)); err == nil {
					for i := 0; i < 12; i++ {
						sleepCtx(ctx, 120*time.Millisecond)
						if ctx.Err() != nil {
							return inst
						}
						fresh := r.observe(ctx, false)
						if fresh == nil {
							break
						}
						nw := x11WindowInObs(fresh, w.ID)
						if nw == nil {
							break
						}
						if !nw.Maximized && !nw.Fullscreen {
							r.recogRef = fresh
							return windowInstanceOn(inst, *nw)
						}
					}
				}
			}
		}
	}
	if inst.Rect.Area() < screen.Area()*85/100 {
		return inst
	}
	for _, p := range r.s.Plans("act.maximize", CWindow) {
		if p.Primitive != "act.click" {
			continue
		}
		r.event("reach", CWindow, "", "the window fills the screen: its maximize button is pressed to let it move")
		r.rep = nil
		syn := &Resolution{ConceptID: CWindow, ConceptName: inst.ConceptName, ActionID: "act.maximize", ActionName: "maximize", ActOn: CWindow, Params: map[string]any{}}
		r.plan = p
		r.actAndVerify(ctx, syn, p, inst, 0)
		sleepCtx(ctx, 400*time.Millisecond)
		r.observe(ctx, true)
		if again := r.recognize(ctx, CWindow); again != nil && again.Rect.Area() < screen.Area()*85/100 {
			return again
		}
		return inst
	}
	return inst
}

// resetScreen puts the desktop back in order between rounds of trying:
// menus and dialogs are dismissed (Escape, which every menu and dialog
// honors), and the cursor is moved off what was being tried, so hover
// states do not color the next look.
func (r *Runner) resetScreen(ctx context.Context) {
	// Only what is open is dismissed: Escape on a bare desktop reaches
	// nothing, but it is still a key sent for no reason.
	if !r.onScreen(CMenu) && !r.onScreen("desktop.dialog") && !r.onScreen("desktop.context-menu") {
		screen := obsRectSize(r)
		if r.deps.Actuator != nil {
			_ = r.deps.Actuator.MoveTo(ctx, screen.X1-60, screen.Y1-90)
		}
		return
	}
	for i := 0; i < 2; i++ {
		if ctx.Err() != nil {
			return
		}
		_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
		sleepCtx(ctx, 250*time.Millisecond)
	}
	screen := obsRectSize(r)
	if r.deps.Actuator != nil {
		_ = r.deps.Actuator.MoveTo(ctx, screen.X1-60, screen.Y1-90)
	}
	r.event("explore", "", "", "screen reset: menus dismissed, cursor moved aside")
}

// ensureFocused gives keyboard focus to inst before sending a key or typing,
// unless ConceptMemory already knows this window/rect was just focused.
func (r *Runner) ensureFocused(ctx context.Context, inst *Instance) {
	if inst == nil || r.deps.Actuator == nil || inst.Rect.Empty() {
		return
	}
	// Bare display, desktop, menus, dialogs, or synthetic concept instances
	// don't need a focus click (clicking a menu would dismiss or activate it).
	switch inst.ConceptID {
	case "display", "desktop", CMenu, "desktop.applications-menu", "desktop.context-menu", "desktop.dialog", "de.lock-screen":
		return
	}
	if inst.ID == "concept" || inst.ID == "display" {
		return
	}
	// A window behind another one gets no focus click: the click would land on
	// the window that covers it (a terminal in front of the browser takes
	// Ctrl+T). It is raised through the window manager, which also gives it
	// the keyboard focus.
	obs := r.recogRef
	if obs == nil {
		obs = r.observe(ctx, false)
	}
	if cover, self, covered := topWindowOver(obs, inst); covered {
		if self.ID != 0 {
			_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null", self.ID, self.ID))
			r.s.Memory().SetFact("focused.rect", inst.ConceptID, inst.Rect, 0.95, "action", 30*time.Second)
			name := cover.Title
			if name == "" {
				name = cover.Class
			}
			if name == "" {
				name = "another window"
			}
			r.event("act", inst.ConceptID, "x11.windows", fmt.Sprintf("the %s was covered by %q: its window is brought to the front", inst.ConceptName, name))
			sleepCtx(ctx, 300*time.Millisecond)
			return
		}
	}
	if f, ok := r.s.Memory().GetFact("focused.rect"); ok {
		if prev, ok := f.Value.(Rect); ok && prev.IoU(inst.Rect) >= 0.7 {
			return
		}
	}
	// Click a safe focus point: top-left/third of the window's header (away
	// from right-side close/max/min buttons), or center for small controls.
	fx, fy := inst.Rect.Center()
	if inst.Rect.W() >= 140 && inst.Rect.H() >= 80 {
		fx = inst.Rect.X0 + max(24, inst.Rect.W()/3)
		fy = inst.Rect.Y0 + min(16, max(6, inst.Rect.H()/12))
	}
	// A browser window draws its tabs in that very header row: a click on a
	// tab would switch to it. The empty strip beside the new-tab "+" only
	// focuses the window.
	if bx, by, ok := r.browserFocusSpot(ctx, inst.Rect); ok {
		fx, fy = bx, by
	}
	if err := r.deps.Actuator.Click(ctx, fx, fy); err == nil {
		r.s.Memory().SetFact("focused.rect", inst.ConceptID, inst.Rect, 0.95, "action", 30*time.Second)
		r.event("act", inst.ConceptID, "focus", fmt.Sprintf("focused %s at (%d,%d)", inst.ConceptName, fx, fy))
		r.s.Memory().RecordAction(inst.ConceptID, inst.ConceptName, fmt.Sprintf("focused %s at (%d,%d)", inst.ConceptName, fx, fy))
		sleepCtx(ctx, 100*time.Millisecond)
	}
}

// desktopPassword is the password of the desktop's account, when it has one
// (DESKTOP_PASSWORD): what a lock screen takes.
func desktopPassword() string { return strings.TrimSpace(os.Getenv("DESKTOP_PASSWORD")) }

// unlockIfLocked gets past a lock screen before anything else is tried. A
// fresh full observation decides whether the screen is locked: a stale frame,
// or a panel-shaped patch of wallpaper found behind the lock surface, must
// not hide the locked state. It reports whether the screen is usable now —
// unlocked, or never locked.
func (r *Runner) unlockIfLocked(ctx context.Context) bool {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ctx.Err() == nil
	}
	if !lockScreenCovers(obs) {
		return true
	}
	r.event("judge", "de.lock-screen", "", "the screen is locked: unlocking it before anything else")
	if r.unlockScreen(ctx) {
		return true
	}
	if f := r.s.LatestFrame(); f != nil && !lockScreenCovers(f) {
		return true
	}
	return false
}

// unlockScreen wakes the lock screen, focuses the password input (trying both
// center and lower-center greeter positions), types DESKTOP_PASSWORD if set +
// Enter, and falls back to standard Linux session-unlock commands when needed.
// Returns true only when the lock screen is confirmed gone.
func (r *Runner) unlockScreen(ctx context.Context) bool {
	screen := obsRectSize(r)
	// Greeter password fields sit in the middle of the screen: KDE's a little
	// below center (~57% of the height), GNOME's centered, Xfce's lower.
	spots := [][2]int{
		{screen.X0 + screen.W()/2, screen.Y0 + screen.H()*57/100},
		{screen.X0 + screen.W()/2, screen.Y0 + screen.H()/2},
		{screen.X0 + screen.W()/2, screen.Y0 + screen.H()*2/3},
		{screen.X0 + screen.W()/2, screen.Y0 + screen.H()*3/4},
	}
	if f := r.s.LatestFrame(); f != nil {
		for _, tf := range f.Evidence("desktop.text-field") {
			spots = append([][2]int{{tf.Rect.X0 + tf.Rect.W()/2, tf.Rect.Y0 + tf.Rect.H()/2}}, spots...)
			break
		}
	}
	for attempt, pt := range spots {
		if ctx.Err() != nil {
			return false
		}
		r.event("explore", "de.lock-screen", "", fmt.Sprintf("unlocking lock screen (attempt %d at %d,%d)", attempt+1, pt[0], pt[1]))
		if r.deps.Actuator != nil {
			_ = r.deps.Actuator.Click(ctx, pt[0], pt[1])
			r.s.Memory().RecordAction("de.lock-screen", "lock screen", fmt.Sprintf("unlock attempt %d at (%d,%d)", attempt+1, pt[0], pt[1]))
			sleepCtx(ctx, 400*time.Millisecond)
			if pw := desktopPassword(); pw != "" {
				_ = r.deps.Actuator.TypeText(ctx, pw)
			}
			_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		}
		sleepCtx(ctx, 900*time.Millisecond)
		f := r.observe(ctx, true)
		if ctx.Err() != nil {
			return false
		}
		if f == nil || !lockScreenCovers(f) {
			r.event("met", "de.lock-screen", "", "the lock screen is gone")
			return true
		}
	}
	// Fallback: try standard Linux screen-locker unlock commands (only those installed).
	if r.deps.Actuator != nil {
		unlockCmds := []string{
			"loginctl unlock-sessions",
			"xfce4-screensaver-command -d",
			"xscreensaver-command -deactivate",
			"qdbus6 org.kde.screensaver /ScreenSaver SetActive false",
			"qdbus org.kde.screensaver /ScreenSaver SetActive false",
			"qdbus6 org.freedesktop.ScreenSaver /ScreenSaver SetActive false",
			"qdbus org.freedesktop.ScreenSaver /ScreenSaver SetActive false",
		}
		for _, cmd := range unlockCmds {
			if ctx.Err() != nil {
				return false
			}
			bin := commandBinary(cmd)
			if bin == "" || !toolAvailable(bin) {
				continue
			}
			_ = r.deps.Actuator.Run(ctx, cmd)
			sleepCtx(ctx, 600*time.Millisecond)
			f := r.observe(ctx, true)
			if f == nil || !lockScreenCovers(f) {
				r.event("met", "de.lock-screen", "", "unlocked via "+bin)
				return true
			}
		}
	}
	if r.onScreen("de.lock-screen") {
		if f := r.s.LatestFrame(); f != nil && lockScreenCovers(f) {
			return false
		}
	}
	f := r.s.LatestFrame()
	return f == nil || !lockScreenCovers(f)
}

// meetAlternatives: expectations of one concept in alternative relations (a
// menu below a top panel, above a bottom one) are one expectation with more
// than one possible place — met when any of them is.
func meetAlternatives(exps []*ExpectationState) {
	for _, a := range exps {
		if a.Status != "met" || a.Gone || a.Optional {
			continue
		}
		for _, b := range exps {
			if b == a || b.Status != "waiting" || b.Gone || b.Optional {
				continue
			}
			// Expectations of one group are alternative outcomes of the same
			// action (the applications button opens the menu OR the
			// Application Finder, whichever the desktop has): either confirms.
			if b.ConceptID == a.ConceptID || (a.Group != "" && a.Group == b.Group) {
				b.Status, b.ActualMs, b.Posterior = "met", a.ActualMs, a.Posterior
				// The alternative that was actually seen names the outcome
				// ("the page loaded" or "downloaded file x.tar.gz").
				b.ConceptName = a.ConceptName
			}
		}
	}
}

// expectedArea returns the screen area where a concept expected in the given
// spatial relation to a rect is looked for.
func expectedArea(relation string, ref Rect, screen Rect) Rect {
	switch relation {
	case "rel.below":
		return Rect{X0: ref.X0 - 400, Y0: ref.Y1 - 4, X1: ref.X1 + 700, Y1: ref.Y1 + 700}.Clamp(screen.X1, screen.Y1)
	case "rel.above":
		return Rect{X0: ref.X0 - 400, Y0: ref.Y0 - 700, X1: ref.X1 + 700, Y1: ref.Y0 + 4}.Clamp(screen.X1, screen.Y1)
	case "rel.near":
		return ref.Pad(250).Clamp(screen.X1, screen.Y1)
	}
	return Rect{}
}

func obsRectSize(r *Runner) Rect {
	if f := r.s.LatestFrame(); f != nil {
		return Rect{X0: 0, Y0: 0, X1: f.W, Y1: f.H}
	}
	return Rect{X0: 0, Y0: 0, X1: 1920, Y1: 1080}
}

// regionChanged reports whether the pixels of a rect differ from the
// reference frame (a sparse sample).
func regionChanged(obs, ref *Observation, r Rect) bool {
	if obs == nil || ref == nil || ref.W != obs.W || ref.H != obs.H || r.Area() == 0 {
		return false
	}
	r = r.Clamp(obs.W, obs.H)
	px := &Pixels{obs: obs, prober: "verify"}
	test := NewSeqTest(0.05, 0.6, 2.5)
	for i := 0; i < 60 && test.Status() == "continue"; i++ {
		x, y := r.X0+px.RNG().Intn(r.W()), r.Y0+px.RNG().Intn(r.H())
		test.Add(dist(px.At(x, y), ref.Pix[y*obs.W+x]) > 40)
	}
	return test.Status() == "confirmed"
}

// frameChanged reports whether anything notable changed between the frame
// and its reference, from a sparse sample.
// sentinelDiff counts the sentinel samples (the coarse frame) that differ
// between two frames.
func sentinelDiff(a, b *Observation) int {
	if a == nil || b == nil || a.W != b.W || a.H != b.H {
		return 0
	}
	x, y := a.Sentinel(), b.Sentinel()
	if len(x) != len(y) {
		return 0
	}
	changed := 0
	for i := range x {
		if dist(x[i], y[i]) > 40 {
			changed++
		}
	}
	return changed
}

// rectChanged reports whether pixels inside r (e.g. a selected icon, checkbox,
// or focused button) changed relative to the pre-action reference frame.
// colorChangedIn reports whether the color of the area changed since ref —
// sampled on a grid — and, when a color was named (wantHex), whether the
// area now shows it. A thing that fills the screen (the background, set by a
// host command) is compared over the screen: the windows lying on it are few
// next to it.
func colorChangedIn(obs, ref *Observation, r Rect, wantHex string) (bool, string) {
	if obs == nil || ref == nil || obs.W != ref.W || obs.H != ref.H {
		return false, ""
	}
	box := r.Clamp(obs.W, obs.H)
	if box.W() < 32 || box.H() < 32 {
		box = Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	}
	want, hasWant := parseHexColor(wantHex)
	const grid = 12
	pxA := &Pixels{obs: obs, prober: "pixel.verify"}
	pxB := &Pixels{obs: ref, prober: "pixel.verify"}
	changed, near, total := 0, 0, 0
	for gy := 0; gy < grid; gy++ {
		for gx := 0; gx < grid; gx++ {
			x := box.X0 + (gx*2+1)*box.W()/(grid*2)
			y := box.Y0 + (gy*2+1)*box.H()/(grid*2)
			a, b := pxA.At(x, y), pxB.At(x, y)
			total++
			if dist(a, b) > 40 {
				changed++
			}
			if hasWant && dist(a, want) <= 90 {
				near++
			}
		}
	}
	if total == 0 {
		return false, ""
	}
	// A share of the samples is enough: on a screen with windows and panels
	// on it the background (or the thing) is not every sample.
	if hasWant {
		if near*100 >= total*15 {
			return true, fmt.Sprintf("%d of %d samples now show %s (%d changed)", near, total, wantHex, changed)
		}
		return false, fmt.Sprintf("%d of %d samples show %s (want %s)", near, total, hexColor(pxA.At(box.X0+box.W()/2, box.Y0+box.H()/2)), wantHex)
	}
	if changed*100 >= total*15 {
		return true, fmt.Sprintf("%d of %d samples changed color", changed, total)
	}
	return false, fmt.Sprintf("%d of %d samples changed color", changed, total)
}

// rectChangedFinely samples the frame against the frame before the action
// every 3 pixels inside a rectangle: a few words changed in a text editor's
// document are a couple of dozen pixels there, too little for the coarse
// 5×5 grid of rectChanged over the whole window. The cursor's own box is
// skipped (its blink is not a change).
func rectChangedFinely(obs *Observation, r Rect) bool {
	if obs == nil || r.Empty() {
		return false
	}
	ref := obs.DiffRef
	if ref == nil {
		ref = obs.Prev()
	}
	if ref == nil || ref.W != obs.W || ref.H != obs.H {
		return false
	}
	box := r.Clamp(obs.W, obs.H)
	if box.W() < 4 || box.H() < 4 {
		return false
	}
	changed := 0
	for y := box.Y0; y < box.Y1; y += 3 {
		for x := box.X0; x < box.X1; x += 3 {
			if obs.HasCursor && abs64(x-obs.CursorX) <= 14 && abs64(y-obs.CursorY) <= 14 {
				continue
			}
			if dist(obs.Pix[y*obs.W+x], ref.Pix[y*ref.W+x]) > 28 {
				changed++
				if changed >= 24 {
					return true
				}
			}
		}
	}
	return false
}

func rectChanged(obs *Observation, r Rect) bool {
	if obs == nil || r.Empty() {
		return false
	}
	ref := obs.DiffRef
	if ref == nil {
		ref = obs.Prev()
	}
	if ref == nil || ref.W != obs.W || ref.H != obs.H {
		return false
	}
	box := r.Pad(8).Clamp(obs.W, obs.H)
	if box.W() < 4 || box.H() < 4 {
		return false
	}
	const grid = 5
	pxA := &Pixels{obs: obs, prober: "pixel.verify"}
	pxB := &Pixels{obs: ref, prober: "pixel.verify"}
	changed, total := 0, 0
	for gy := 0; gy < grid; gy++ {
		y := box.Y0 + (gy*2+1)*box.H()/(grid*2)
		for gx := 0; gx < grid; gx++ {
			x := box.X0 + (gx*2+1)*box.W()/(grid*2)
			total++
			if dist(pxA.At(x, y), pxB.At(x, y)) > 24 {
				changed++
			}
		}
	}
	return total > 0 && changed*100 >= total*15
}

// interiorReplaced reports whether the bulk (>=60%) of a window's interior
// pixels changed strongly (>40 per channel), indicating a stacked window
// underneath was revealed rather than a minor hover/focus/caret change.
func interiorReplaced(obs, ref *Observation, r Rect) bool {
	if obs == nil || ref == nil || ref.W != obs.W || ref.H != obs.H || r.W() < 40 || r.H() < 40 {
		return false
	}
	insetX, insetY := r.W()/8, max(36, r.H()/8)
	box := Rect{X0: r.X0 + insetX, Y0: r.Y0 + insetY, X1: r.X1 - insetX, Y1: r.Y1 - insetY}.Clamp(obs.W, obs.H)
	if box.W() < 20 || box.H() < 20 {
		return false
	}
	const grid = 6
	pxA := &Pixels{obs: obs, prober: "pixel.verify"}
	pxB := &Pixels{obs: ref, prober: "pixel.verify"}
	changed, total := 0, 0
	for gy := 0; gy < grid; gy++ {
		y := box.Y0 + (gy*2+1)*box.H()/(grid*2)
		for gx := 0; gx < grid; gx++ {
			x := box.X0 + (gx*2+1)*box.W()/(grid*2)
			total++
			if dist(pxA.At(x, y), pxB.At(x, y)) > 40 {
				changed++
			}
		}
	}
	return total > 0 && changed*100 >= total*60
}

// x11WindowCount returns the number of windows reported in obs.Windows JSON,
// or -1 when unavailable.
func x11WindowCount(obs *Observation) int {
	if obs == nil || obs.Windows == "" {
		return -1
	}
	var snap struct {
		Windows []json.RawMessage `json:"windows"`
	}
	if err := json.Unmarshal([]byte(obs.Windows), &snap); err != nil {
		return -1
	}
	return len(snap.Windows)
}

func pendingExpectations(exps []*ExpectationState) []*ExpectationState {
	var out []*ExpectationState
	for _, e := range exps {
		if e.Status == "waiting" && !e.Optional {
			out = append(out, e)
		}
	}
	return out
}

func allMet(exps []*ExpectationState) bool {
	for _, e := range exps {
		if e.Optional {
			continue // expected, never awaited on its own
		}
		if e.Status != "met" {
			return false
		}
	}
	return true
}

// waitScale scales every wait the engine makes while verifying an action
// (an expectation's MinMs/MaxMs window, the pause between polls). It is 1 on
// a real desktop; the test binary lowers it so a window that never confirms
// does not hold the suite for seconds (the tests' fake catches change at
// once, so a shorter window sees the same thing).
var waitScale = 1.0

// scaledDur scales a fixed pause of the engine ("the screen is still settling
// after its action"): 1 on a real desktop, lower in the tests.
func scaledDur(d time.Duration) time.Duration {
	if waitScale == 1 {
		return d
	}
	return time.Duration(float64(d) * waitScale)
}

// scaledDeadline returns the deadline of a polling loop that waits for the
// screen (or a file) to change: d on a real desktop, shortened with waitScale
// in the tests like the sleeps inside the loop, so a wait that never sees its
// condition runs its usual number of polls in a fraction of the wall time.
func scaledDeadline(d time.Duration) time.Time {
	return time.Now().Add(scaledDur(d))
}

// scaledWait returns an expectation window in real time.
func scaledWait(ms int64) time.Duration {
	if ms <= 0 {
		return 0
	}
	return time.Duration(float64(ms) * waitScale * float64(time.Millisecond))
}

func sleepCtx(ctx context.Context, d time.Duration) bool {
	if d <= 0 {
		return ctx.Err() == nil
	}
	if waitScale != 1 {
		d = time.Duration(float64(d) * waitScale)
		if d <= 0 {
			d = time.Microsecond
		}
	}
	select {
	case <-ctx.Done():
		return false
	case <-time.After(d):
		return true
	}
}

// learn records the outcome of a way: whether this way of reaching the
// goal worked here. Only ways (means edges) and their commands learn —
// recognition is not trained per task.
func (r *Runner) learn(inst *Instance, att Attempt) {
	hit := att.Outcome == "met"
	learned := 0
	// A way learns from whether it worked. A command learns only from its
	// own failure (not installed, exited with an error): when the command
	// ran but the expected result was not confirmed in time, the command is
	// not at fault — the window may have been slow — and it keeps its place.
	if e, ok := r.s.graph.EdgeByID(r.plan.EdgeID); ok && (e.Relation == RelMeans || e.Relation == RelDoneBy) {
		r.s.Learn(e, "", hit)
		learned++
	}
	if cmd, _ := r.plan.Params["cmd"].(string); cmd != "" {
		cmdHit := hit
		if !hit && att.Outcome != "error" {
			cmdHit = true
		}
		for _, cid := range append([]string{r.ep.Target.ActOn}, r.s.graph.Lineage(r.ep.Target.ActOn)...) {
			for _, e := range r.s.graph.Out(cid, RelDoneBy) {
				if e.MetaString("cmd") == cmd {
					r.s.Learn(e, "", cmdHit)
					learned++
				}
			}
		}
	}
	for _, item := range inst.Chain {
		for _, ev := range item.Evidence {
			r.s.RecordOutcome(ev.ProberID, ev.ConceptID, hit)
		}
	}
	r.event("learn", inst.ConceptID, "", fmt.Sprintf("outcome %s → %d way(s) %s", att.Outcome, learned, map[bool]string{true: "reinforced", false: "weakened"}[hit]))
}

// ---- reporting helpers ------------------------------------------------------

func (r *Runner) setPhase(phase string) {
	if phase != PhaseDone && phase != PhaseIdle {
		r.checkpoint("phase", "phase → "+phase)
	}
	r.ep.Phase = phase
	r.ep.UpdatedAt = time.Now()
}

func (r *Runner) subtask(id int, desc string, active bool, action map[string]interface{}) {
	if r.deps.Reporter == nil {
		return
	}
	var actions []map[string]interface{}
	if action != nil {
		actions = append(actions, action)
	}
	r.deps.Reporter.UpdateSubtask(r.deps.TaskID, id, desc, active, actions)
}

func (r *Runner) reportAction(subtaskID int, action map[string]interface{}) {
	if r.deps.Reporter != nil {
		r.deps.Reporter.UpdateAction(r.deps.TaskID, subtaskID, 0, action)
	}
}

func (r *Runner) event(typ, concept, prober, note string, nums ...int64) {
	r.seq++
	ev := TimelineEvent{Seq: r.seq, At: time.Now(), OffsetMs: time.Since(r.ep.StartedAt).Milliseconds(), Type: typ, Concept: concept, Prober: prober, Note: note}
	if len(nums) >= 2 {
		ev.ExpectMinMs, ev.ExpectMaxMs = nums[0], nums[1]
	}
	if len(nums) >= 3 {
		ev.ActualMs = nums[2]
	}
	r.ep.Timeline = append(r.ep.Timeline, ev)
	if len(r.ep.Timeline) > 200 {
		r.ep.Timeline = r.ep.Timeline[len(r.ep.Timeline)-200:]
	}
	r.ep.UpdatedAt = time.Now()
}

// recordAction notes an action on the episode timeline and on the world
// timeline, where it becomes the cause of the screen transitions that follow.
func (r *Runner) recordAction(conceptID, conceptName, summary string) {
	r.lastActionAt = time.Now()
	r.event("act", conceptID, "", summary)
	r.s.Memory().RecordAction(conceptID, conceptName, summary)
}

// conceptName is the display name of a concept (its id when unknown).
func (r *Runner) conceptName(id string) string {
	if c, ok := r.s.graph.Get(id); ok && c.Name != "" {
		return c.Name
	}
	return id
}

// emit publishes a snapshot (rate limited unless forced).
func (r *Runner) emit(force bool) {
	if r.deps.Emit == nil {
		return
	}
	if !force && time.Since(r.lastEmit) < 120*time.Millisecond {
		return
	}
	r.lastEmit = time.Now()
	r.deps.Emit(r.s.Snapshot(r.ep))
}

// lastProbeCount returns the pixels probed to confirm the last expectation.
func (r *Runner) lastProbeCount() int {
	if f := r.s.LatestFrame(); f != nil {
		return f.PixelsProbed()
	}
	return 0
}

func (r *Runner) expectedName() string {
	if len(r.ep.Expectations) > 0 {
		return r.ep.Expectations[0].ConceptName
	}
	return "the expected outcome"
}

func (r *Runner) actualDur() string {
	for _, e := range r.ep.Expectations {
		if e.Status == "met" {
			return fmt.Sprintf("%dms", e.ActualMs)
		}
	}
	return "a moment"
}

func (r *Runner) finish(status, msg string) error {
	r.setPhase(PhaseDone)
	if n := len(r.bgHidden); n > 0 {
		msg += fmt.Sprintf(" (the desktop was covered by %d window(s): the covering window(s) were minimized first, the color verified on the desktop's own pixels, then the window(s) shown again)", n)
	}
	r.restoreBackgroundWindows(r.taskCtx())
	r.bgHidden = nil
	r.ep.Outcome = status
	r.ep.Summary = msg
	r.event(status, "", "", msg)
	// Close the stretch this task opened on the world timeline; the events
	// in between (appeared/moved/action/goal) then belong to it.
	target, targetName := "", ""
	if r.ep.Target != nil {
		target, targetName = r.ep.Target.ConceptID, r.ep.Target.ConceptName
	}
	// What this task was and named goes to semantic memory before it closes,
	// so "what was I doing?" has the last task to read; the appearance hint
	// only lived for this task.
	r.recordTaskMemory()
	r.s.SetVisualHints(nil)
	r.s.SetLookTarget("")
	r.s.SetLookScope("", "")
	r.s.Memory().RecordEvent("task-end", target, targetName, fmt.Sprintf("%s: %s", status, msg), time.Since(r.ep.StartedAt).Milliseconds())
	// A file-system step remembers what it changed on disk and which windows
	// were opened, before the episode is written down: undo reads them.
	if r.fsStepRes != nil && status == executionengine.StatusCompleted {
		fctx := r.ctx
		if fctx == nil {
			fctx = context.Background()
		}
		r.recordFSEffect(fctx, r.fsStepRes)
		switch r.fsStepRes.ActionID {
		case "act.open", "act.create", "act.rename", "act.delete":
			att := Attempt{Index: len(r.ep.Attempts) + 1, ActionID: r.fsStepRes.ActionID, Goal: r.fsStepRes.ActionID,
				ConceptID: r.fsStepRes.ConceptID, Outcome: "met", At: time.Now(),
				WindowsBefore: r.fsStepWinsBefore, WindowsAfter: r.appWindowsNow(fctx)}
			r.ep.Attempts = append(r.ep.Attempts, att)
		}
		r.fsStepRes = nil
	}
	detail, _ := json.Marshal(r.ep)
	// Everything the engine saw, thought and did during this task is kept
	// as one file, so the whole execution can be replayed and studied later.
	r.s.WriteTaskLog(r.ep, detail)
	r.s.SelfHeal()
	r.s.AppendEpisode(EpisodeRecord{ID: r.ep.ID, TaskID: r.ep.TaskID, Target: conceptOr(r.ep.Target), Action: actionOr(r.ep.Target), Status: status,
		Attempts: len(r.ep.Attempts), StartedAt: r.ep.StartedAt, EndedAt: time.Now(), Duration: time.Since(r.ep.StartedAt), Detail: detail})
	r.emit(true)
	if r.deps.Reporter != nil {
		r.deps.Reporter.UpdateTaskStatus(r.deps.TaskID, status, msg)
	}
	return nil
}

func conceptOr(res *Resolution) string {
	if res != nil {
		return res.ConceptID
	}
	return ""
}

func actionOr(res *Resolution) string {
	if res != nil {
		return res.ActionID
	}
	return ""
}

func (r *Runner) fail(ctx context.Context, msg string) error {
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	return r.finish(executionengine.StatusBroken, msg)
}

func (r *Runner) cancel(ctx context.Context) error {
	return r.finish(executionengine.StatusCanceled, "Task canceled")
}

func infoOf(obs *Observation) *FrameInfo {
	i := obs.Info()
	return &i
}

// AppendEpisode records a finished episode and keeps it for the UI.
func (s *Space) AppendEpisode(ep EpisodeRecord) {
	s.mu.Lock()
	s.episodes = append([]EpisodeRecord{ep}, s.episodes...)
	if len(s.episodes) > 50 {
		s.episodes = s.episodes[:50]
	}
	s.mu.Unlock()
	if s.store != nil {
		if err := s.store.AppendEpisode(ep); err != nil {
			log.Printf("[concept-space] append episode: %v", err)
		}
	}
}

// SetCurrentEpisode makes an episode the live one shown by the UI.
func (s *Space) SetCurrentEpisode(ep *Episode) {
	s.mu.Lock()
	s.current = ep
	s.mu.Unlock()
}

// CurrentEpisode returns the live episode (nil when idle).
func (s *Space) CurrentEpisode() *Episode {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.current
}

// RecentEpisodes returns the most recent episode records.
func (s *Space) RecentEpisodes(limit int) []EpisodeRecord {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := append([]EpisodeRecord(nil), s.episodes...)
	if len(out) > limit {
		out = out[:limit]
	}
	return out
}

// Snapshot builds the live UI state around an episode.
func (s *Space) Snapshot(ep *Episode) *Snapshot {
	s.mu.RLock()
	defer s.mu.RUnlock()
	snap := &Snapshot{Engine: EngineInfo{Name: EngineName, FullName: EngineFullName, Version: EngineVersion}, Env: s.env, Phase: PhaseIdle, UpdatedAt: time.Now(),
		Concepts: s.graph.ConceptCount(), Edges: len(s.graph.Edges()), Probers: []ProberView{}, Beliefs: []BeliefView{}, Memory: s.memory.Snapshot(), Step: s.step.View()}
	snap.Thresholds.Identify = s.config.IdentifyThreshold
	snap.Thresholds.Hard = s.config.HardThreshold
	if ep == nil {
		ep = s.current
	}
	if ep != nil {
		snap.Phase = ep.Phase
		snap.Task = ep
		snap.Frame = ep.Frame
		snap.OnScreen = ep.OnScreen
		// Light polls carry no evaluation: the labels stay what the last
		// full look saw, until the next full look replaces them.
		if len(snap.OnScreen) == 0 {
			// Read under the read lock already held: SeenOnScreen would take
			// the same read lock a second time, and a recursive read lock
			// deadlocks as soon as a writer (recordRun, SetCurrentEpisode) is
			// waiting for the lock.
			snap.OnScreen = s.seenOnScreen
		}
		if snap.Frame == nil && len(s.frames) > 0 {
			f := s.frames[len(s.frames)-1].Info()
			snap.Frame = &f
		}
	}
	for _, p := range s.registry.List() {
		v := ProberView{ID: p.ID(), Kind: p.Kind(), Description: p.Desc(), Concepts: s.graph.ProberConcepts(p.ID())}
		for _, cid := range v.Concepts {
			if sc := s.runtime[scoreKey(p.ID(), cid, "runtime")]; sc != nil {
				v.Runs += sc.Runs
				v.Hits += sc.Samples
				if sc.TP > 0 || sc.FP > 0 {
					v.Runtime = scoreView(sc)
				}
			}
			if sc, ok := s.scores[scoreKey(p.ID(), cid, "benchmark")]; ok {
				v.Benchmark = scoreView(&sc)
			}
		}
		for _, run := range s.runsFor(p.ID()) {
			v.Runs++
			if run.Hits > 0 {
				v.Hits++
			}
		}
		snap.Probers = append(snap.Probers, v)
	}
	for key, l := range s.learned {
		if l.Count() == 0 {
			continue
		}
		e, ok := s.graph.EdgeByID(edgeKeyOf(key))
		if !ok {
			continue
		}
		snap.Beliefs = append(snap.Beliefs, BeliefView{Kind: "edge", Key: key, From: e.From, To: e.To, Relation: e.Relation, P: round(s.edgeProb(e), 3), PBase: e.P, Successes: l.Successes, Failures: l.Failures})
	}
	for key, v := range s.envStats {
		if strings.HasPrefix(key, "edge:") {
			if e, ok := s.graph.EdgeByID(strings.TrimPrefix(key, "edge:")); ok {
				snap.Beliefs = append(snap.Beliefs, BeliefView{Kind: "stat", Key: key, From: e.From, To: e.To, Relation: e.Relation, P: round(v, 3), PBase: e.P})
			}
			continue
		}
		if !strings.HasPrefix(key, "fpr:") && !strings.HasPrefix(key, "prior:") {
			snap.Beliefs = append(snap.Beliefs, BeliefView{Kind: "stat", Key: key, P: round(v, 3)})
		}
	}
	sort.SliceStable(snap.Beliefs, func(i, j int) bool {
		return math.Abs(snap.Beliefs[i].P-snap.Beliefs[i].PBase) > math.Abs(snap.Beliefs[j].P-snap.Beliefs[j].PBase)
	})
	for _, list := range s.prototypes {
		snap.Prototypes += len(list)
	}
	snap.Foci = []Focus{}
	if sent := s.sentinel; sent != nil {
		if latest := sent.Latest(); latest != nil {
			cp := *latest
			snap.Entropy = &cp
		}
		snap.Foci = sent.Foci()
	}
	// Read under the lock already held (EntropyAreas would lock again: a
	// recursive read lock deadlocks as soon as a writer is waiting).
	snap.Areas = append([]HighEntropyRegion(nil), s.entropyAreas...)
	return snap
}

// runsFor returns the prober runs of the current frames.
func (s *Space) runsFor(proberID string) []ProberRun {
	var out []ProberRun
	for _, f := range s.frames {
		for _, run := range f.Runs() {
			if run.ProberID == proberID {
				out = append(out, run)
			}
		}
	}
	return out
}

func edgeKeyOf(learnedKey string) string {
	if i := strings.Index(learnedKey, "@"); i >= 0 {
		return learnedKey[:i]
	}
	return learnedKey
}

// EdgeView is an edge with its effective probability and learned counts.
type EdgeView struct {
	*Edge
	PEffective float64 `json:"pEffective"`
	Successes  float64 `json:"successes"`
	Failures   float64 `json:"failures"`
}

// ConceptDetail is the full state of one concept for the UI.
type ConceptDetail struct {
	Concept      *Concept    `json:"concept"`
	Out          []*EdgeView `json:"out"`
	In           []*EdgeView `json:"in"`
	Requirements []*EdgeView `json:"requirements"`
	Anchors      []string    `json:"anchors"`
	Instances    []*Instance `json:"instances"`
	Salient      bool        `json:"salient"`
	// Versioning: how many revisions the concept has and its newest one.
	Revisions int64     `json:"revisions,omitempty"`
	LatestRev *Revision `json:"latestRevision,omitempty"`
}

func (s *Space) edgeView(e *Edge) *EdgeView {
	v := &EdgeView{Edge: e, PEffective: round(s.edgeProb(e), 3)}
	if l, ok := s.learned[e.ID]; ok {
		v.Successes, v.Failures = l.Successes, l.Failures
	}
	return v
}

// AllView is the whole concept space as the catalogue the Execution engines
// view lists: every concept and every relation, with all their metainfo.
// DurationMs is how long a concept typically takes to appear or disappear
// (the most specific "duration" edge on it or on its kind), in milliseconds.
func (s *Space) DurationMs(conceptID string) (int64, int64, bool) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	for _, cid := range append([]string{conceptID}, s.graph.Ancestors(conceptID)...) {
		for _, e := range s.graph.Out(cid, RelDuration) {
			if mx := e.MetaFloat("maxMs"); mx > 0 {
				return int64(e.MetaFloat("minMs")), int64(mx), true
			}
		}
	}
	return 0, 0, false
}

func (s *Space) AllView() map[string]interface{} {
	s.mu.RLock()
	defer s.mu.RUnlock()
	concepts := make([]map[string]interface{}, 0, s.graph.ConceptCount())
	for _, c := range s.graph.Concepts() {
		concepts = append(concepts, map[string]interface{}{
			"id": c.ID, "name": c.Name, "description": c.Description, "kind": c.Kind, "aliases": c.Aliases,
			"probers": c.Probers, "prior": round(c.Prior, 3), "falsePositive": round(c.FalsePositive, 3), "assumed": round(c.Assumed, 3),
			"salient": c.Salient, "taskable": c.Taskable, "passive": c.Passive, "hidden": c.Hidden, "attributes": c.Attributes,
			"p": round(s.edgeProbPrior(c.Prior), 3),
		})
	}
	edges := make([]map[string]interface{}, 0, len(s.graph.Edges()))
	for _, e := range s.graph.Edges() {
		edges = append(edges, map[string]interface{}{
			"id": e.ID, "from": e.From, "to": e.To, "relation": e.Relation, "p": round(s.edgeProb(e), 3), "pPrior": round(e.P, 3),
			"optional": e.Optional, "meta": e.Meta,
		})
	}
	return map[string]interface{}{"concepts": concepts, "edges": edges}
}

func (s *Space) edgeProbPrior(p float64) float64 { return p }

// GraphView returns the neighborhood of a concept (default: the target of the
// current episode, else the applications button).
func (s *Space) GraphView(conceptID string, depth int) map[string]interface{} {
	if conceptID == "" {
		if ep := s.CurrentEpisode(); ep != nil && ep.Target != nil {
			conceptID = ep.Target.ConceptID
		} else {
			conceptID = CApplicationsButton
		}
	}
	if depth <= 0 || depth > 4 {
		depth = 2
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	if _, ok := s.graph.Get(conceptID); !ok {
		conceptID = CApplicationsButton
	}
	nodes, edges := s.graph.Neighborhood(conceptID, depth)
	views := make([]*EdgeView, 0, len(edges))
	for _, e := range edges {
		views = append(views, s.edgeView(e))
	}
	return map[string]interface{}{"root": conceptID, "nodes": nodes, "edges": views}
}

// ConceptDetail returns the full state of a concept.
func (s *Space) ConceptDetail(conceptID string) *ConceptDetail {
	s.mu.RLock()
	defer s.mu.RUnlock()
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil
	}
	d := &ConceptDetail{Concept: c, Anchors: s.graph.AnchorConcepts(conceptID), Salient: c.Salient, Instances: []*Instance{}}
	if s.revisions != nil {
		d.Revisions = s.revisions.Count(RevScopeConcept, conceptID)
		if rev, ok := s.revisions.Latest(RevScopeConcept, conceptID); ok {
			d.LatestRev = &rev
		}
	}
	for _, e := range s.graph.Out(conceptID, "") {
		d.Out = append(d.Out, s.edgeView(e))
	}
	for _, e := range s.graph.In(conceptID, "") {
		d.In = append(d.In, s.edgeView(e))
	}
	for _, e := range s.graph.Requirements(conceptID) {
		d.Requirements = append(d.Requirements, s.edgeView(e))
	}
	seen := map[string]bool{}
	if s.current != nil {
		for _, list := range [][]*Instance{s.current.OnScreen, s.current.Instances} {
			for _, inst := range list {
				if inst.ConceptID == conceptID && !seen[inst.ID] {
					seen[inst.ID] = true
					d.Instances = append(d.Instances, inst)
				}
			}
		}
	}
	return d
}

// fmtRect is the compact text form of a rect.
func fmtRect(r Rect) string { return fmt.Sprintf("(%d,%d) %dx%d", r.X0, r.Y0, r.W(), r.H()) }

// capKind keeps at most n instances of a concept in an on-screen summary.
func capKind(list []*Instance, conceptID string, n int) []*Instance {
	out := make([]*Instance, 0, len(list))
	count := 0
	for _, inst := range list {
		if inst.ConceptID == conceptID {
			count++
			if count > n {
				continue
			}
		}
		out = append(out, inst)
	}
	return out
}

// actOnRunDialog reports whether a way types into the desktop's run dialog.
func (r *Runner) actOnRunDialog(plan Plan, inst *Instance) bool {
	return plan.Target == "desktop.run-dialog" || (inst != nil && r.s.graph.IsA(inst.ConceptID, "desktop.run-dialog"))
}

// displayAreaOf is where a calculator's display is on a frame: the display
// area as the pixels found it, else from the concept space — the display lies
// above the number pad (rel.above), so it is the window's part above the
// pad's buttons.
func displayAreaOf(obs *Observation, inst *Instance) (Rect, bool) {
	for _, cid := range []string{"calc.display", "desktop.display-area"} {
		for _, e := range obs.Evidence(cid) {
			if e.Conf >= 0.4 && (e.Rect.ContainsRect(inst.Rect) || e.Rect.Pad(8).Overlaps(inst.Rect.Pad(8))) {
				return e.Rect, true
			}
		}
	}
	var win Rect
	have := false
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.OverrideRedirect && w.rect().Pad(2).ContainsRect(inst.Rect) {
			win, have = w.rect(), true
			break
		}
	}
	// A key of the calculator lies below its display: the display's box (the
	// parts prober's) anywhere in the window that holds the key is the
	// display — the key's own neighbourhood is the number pad.
	if have {
		for _, cid := range []string{"calc.display", "desktop.display-area"} {
			for _, e := range obs.Evidence(cid) {
				if e.Conf >= 0.4 && win.ContainsRect(e.Rect) {
					return e.Rect, true
				}
			}
		}
	}
	if !have {
		return Rect{}, false
	}
	pad := Rect{}
	n := 0
	for d := 0; d <= 9; d++ {
		for _, e := range obs.Evidence("desktop.button-digit-" + itoa(d)) {
			if win.ContainsRect(e.Rect) {
				if n == 0 {
					pad = e.Rect
				} else {
					pad = Rect{X0: min(pad.X0, e.Rect.X0), Y0: min(pad.Y0, e.Rect.Y0), X1: max(pad.X1, e.Rect.X1), Y1: max(pad.Y1, e.Rect.Y1)}
				}
				n++
			}
		}
	}
	top := win.Y0 + 34
	if n > 0 && pad.Y0-6 > top {
		return Rect{X0: win.X0 + 8, Y0: top, X1: win.X1 - 8, Y1: pad.Y0 - 6}, true
	}
	return Rect{X0: win.X0 + 8, Y0: top, X1: win.X1 - 8, Y1: min(win.Y1, top+max(60, win.H()*45/100))}, true
}

// readDisplay reads the text of a display: its digits, read by their masks
// whatever their size (a calculator's display shows them large).
func readDisplay(obs *Observation, r Rect) string {
	return ReadDigitsIn(obs, r)
}

// textInk is the share of a thing's body that is ink (pixels other than the
// body's own color): text, output. The border and the top rows (a prompt
// line) are left out, so a cleared terminal is near zero and one with output
// is not.
func textInk(obs *Observation, r Rect) float64 {
	if obs == nil || r.W() < 60 || r.H() < 90 {
		return 0
	}
	// The border (14 px) and a scrollbar at the right (28 px) are not content.
	body := Rect{X0: r.X0 + 14, Y0: r.Y0 + 60, X1: r.X1 - 28, Y1: r.Y1 - 14}.Clamp(obs.W, obs.H)
	if body.W() < 40 || body.H() < 40 {
		return 0
	}
	px := &Pixels{obs: obs, prober: "verify"}
	ground := dominantColor(obs, body, 8)
	ink, n := 0, 0
	for y := body.Y0; y < body.Y1; y += 2 {
		for x := body.X0; x < body.X1; x += 2 {
			n++
			if dist(px.At(x, y), ground) > 60 {
				ink++
			}
		}
	}
	if n == 0 {
		return 0
	}
	return float64(ink) / float64(n)
}

// x11WindowAt reports whether a visible application window of the window
// manager lies over the rect (most of it).
func x11WindowAt(obs *Observation, r Rect) bool {
	if obs == nil || r.Empty() {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		// Any window the window manager lists there — a popup menu as much
		// as an application window — means the thing is not gone.
		if !w.app() && !w.OverrideRedirect {
			continue
		}
		if w.rect().Intersection(r).Area()*10 >= r.Area()*5 {
			return true
		}
	}
	return false
}

// appWindowIDs lists the window manager's ids of the visible application
// windows (what undo compares before and after an action).
func appWindowIDs(ws []x11Window) []uint32 {
	var out []uint32
	for _, w := range ws {
		if w.app() && !w.Minimized && w.ID != 0 {
			out = append(out, w.ID)
		}
	}
	return out
}

// windowActedOn is the window manager's window that lies over an acted rect.
func windowActedOn(obs *Observation, r Rect) uint32 {
	best, bestArea := uint32(0), 0
	for _, w := range x11WindowsOf(obs) {
		if !w.app() {
			continue
		}
		if a := w.rect().Intersection(r).Area(); a > bestArea {
			best, bestArea = w.ID, a
		}
	}
	return best
}

func boolF(b bool) float64 {
	if b {
		return 1
	}
	return 0
}

// waitLabel names a wait duration for a person ("1 minute 30 seconds").
func waitLabel(ms int) string {
	total := ms / 1000
	if total <= 0 {
		return fmt.Sprintf("%d ms", ms)
	}
	h := total / 3600
	m := (total % 3600) / 60
	sec := total % 60
	var parts []string
	if h > 0 {
		parts = append(parts, fmt.Sprintf("%d h", h))
	}
	if m > 0 {
		parts = append(parts, fmt.Sprintf("%d min", m))
	}
	if sec > 0 || len(parts) == 0 {
		parts = append(parts, fmt.Sprintf("%d s", sec))
	}
	return strings.Join(parts, " ")
}

// closeWindowCount reports whether an act.close / act.minimize request is
// handled by the window-closing path (a window or one program's windows) and
// how many: 0 means every window of the program, 1 one window, n from
// "close N windows". ok is false for actions that are not about a window or
// program.
//
// The rule for a request that names only a program ("close the calculator",
// "close the terminal", "minimize firefox") is: every window of that program.
// The program is what the person wants gone — two calculator windows open and
// "close the calculator" leaving one behind is not what was asked. The same
// holds for every program (two terminals and "close the terminal" closes both
// terminals, as "close the file manager" closes every file-manager window).
// A request that singles out one window still closes just that one: a side or
// a size ("close the right calculator", "close the bigger terminal window",
// "the left one"), the word "window" ("close the calculator window"), "one"
// ("close one calculator"), or a count ("close 2 calculators", handled by the
// caller). "all"/"every"/"each"/"both" spell the rule out and mean the same.
func (r *Runner) closeWindowCount(res *Resolution, actOn string) (int, bool) {
	if actOn == CWindow {
		return 1, true
	}
	if !r.s.graph.IsA(actOn, "program") {
		return 0, false
	}
	if res != nil && wantsAllWindows(r.deps.Request) {
		return 0, true
	}
	if res != nil {
		if w, _ := res.Params["where"].(string); w != "" {
			return 1, true // "close the right calculator"
		}
		if s, _ := res.Params["size"].(string); s != "" {
			return 1, true // "close the bigger terminal window"
		}
	}
	if singlesOutOneWindow(r.deps.Request) {
		return 1, true
	}
	return 0, true
}

// singlesOutOneWindow reports whether the request names one window of its
// program rather than the program: a side or a size ("the right calculator",
// "the bigger terminal"), the word "window" ("close the calculator window"),
// or "one" ("close one calculator"). A bare program name ("close the
// calculator") is not one window: it is the program (see closeWindowCount).
func singlesOutOneWindow(request string) bool {
	low := strings.ToLower(request)
	toks := Tokenize(low)
	for _, t := range toks {
		switch t {
		case "window", "one", "this", "that", "active", "focused", "current":
			return true
		}
	}
	if locationOf(toks) != "" {
		return true
	}
	return windowSizeWord(low) != ""
}

// removingGoal reports whether the goal takes something away (closing or
// hiding a window): such a goal is never reached by bringing its target on
// screen first.
func removingGoal(actionID string) bool {
	switch actionID {
	case "act.close", "act.minimize", "act.close-all", "act.minimize-all", "act.show-desktop":
		return true
	}
	return false
}

// openedFileBase is the base name of the file an open request names ("open
// /root/shopping.txt in a text editor" → shopping.txt), "" when none.
func openedFileBase(res *Resolution) string {
	if res == nil || res.Params == nil {
		return ""
	}
	if p, _ := res.Params["path"].(string); p != "" {
		return filepath.Base(filepath.Clean(expandPath(p)))
	}
	return ""
}

// carriedPlacementClause rewrites a clause that names only a thing and a
// side ("terminal to the right" after "move one terminal to the left") into
// the placement the step before made ("move terminal to the right"), when the
// step before was a placement (a move or a tile). Without the verb the clause
// reads as a press of the arrow key. ok is false when nothing is changed.
func carriedPlacementClause(g *Graph, clause string, last *Resolution, whole string) (string, bool) {
	if last == nil || (last.ActionID != "act.move" && last.ActionID != "act.tile") {
		return clause, false
	}
	if clauseNamesKeyVerb(clause) {
		return clause, false
	}
	r := ResolveLocalCtx(g, clause, ResolveContext{Whole: whole})
	if r == nil || r.ActionID != "act.key" {
		return clause, false
	}
	if k, _ := r.Params["key"].(string); k != "left" && k != "right" && k != "top" && k != "bottom" {
		return clause, false
	}
	moved := "move " + clause
	if mv := ResolveLocalCtx(g, moved, ResolveContext{Whole: whole}); mv != nil && mv.ActionID == "act.move" {
		return moved, true
	}
	return clause, false
}

// clauseNamesKeyVerb reports whether a clause says a key is pressed ("press
// right", "hit enter", "type ..."): such a clause is a key press of its own,
// never a placement carried over from the step before.
func clauseNamesKeyVerb(clause string) bool {
	for _, w := range Tokenize(clause) {
		switch w {
		case "press", "key", "hotkey", "shortcut", "tap", "hit", "type", "click", "push", "enter":
			return true
		}
	}
	return false
}

// settling reports whether a pending expectation waits for the screen to stop
// changing: its thing showed (the address bar reads the site, the page
// loaded) and the next unchanged frame is the confirmation, so a frame that
// did not change since the last look must still be looked at.
func settling(pending []*ExpectationState) bool {
	for _, e := range pending {
		if e.Settling && e.Status == "waiting" {
			return true
		}
	}
	return false
}

// clauseIsBareEnter reports whether a clause is only a press of the Enter
// key ("press enter", "hit enter").
func clauseIsBareEnter(g *Graph, clause string) bool {
	res := ResolveLocalCtx(g, clause, ResolveContext{})
	if res == nil || res.ActionID != "act.key" {
		return false
	}
	k, _ := res.Params["key"].(string)
	return k == "enter"
}

// stepSubmittedWithEnter reports whether a step already pressed Enter on what
// it typed: opening a site in the browser (its address bar way types the
// address and presses Enter). A following "press enter" clause names what
// that step did, not another key press.
func stepSubmittedWithEnter(g *Graph, last *Resolution) bool {
	if last == nil {
		return false
	}
	return last.ActionID == "act.open" && g.IsA(last.ConceptID, "web.site")
}
