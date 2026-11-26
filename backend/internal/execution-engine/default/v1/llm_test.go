package defaultengine

import (
	"context"
	"reflect"
	"testing"

	"useless-agent/internal/llm"
)

type fakeLLMClient struct {
	responses []string
	calls     int
}

func (c *fakeLLMClient) Close() error { return nil }

func (c *fakeLLMClient) CreateChatCompletion(context.Context, *llm.ChatCompletionRequest) (*llm.ChatCompletionResponse, error) {
	content := ""
	if c.calls < len(c.responses) {
		content = c.responses[c.calls]
	}
	c.calls++
	resp := &llm.ChatCompletionResponse{}
	resp.Choices = append(resp.Choices, struct {
		Message struct {
			Content string `json:"content"`
		} `json:"message"`
	}{})
	resp.Choices[0].Message.Content = content
	return resp, nil
}

func (c *fakeLLMClient) CreateChatCompletionStream(context.Context, *llm.ChatCompletionRequest) (llm.ChatCompletionStream, error) {
	return nil, nil
}

func (c *fakeLLMClient) EstimateTokensFromMessages([]llm.Message) *llm.TokenEstimate {
	return &llm.TokenEstimate{EstimatedTokens: 1}
}

type fakeLLMAccess struct{ client *fakeLLMClient }

func (f fakeLLMAccess) Client(provider, model string) (llm.Client, string, error) {
	return f.client, "test-model", nil
}

func TestParseSubtasksJSONRawArray(t *testing.T) {
	got, err := parseSubtasksJSON(`[{"id":1,"description":"open menu"},{"id":2,"description":"click browser"}]`)
	if err != nil {
		t.Fatal(err)
	}
	want := []SubTask{{1, "open menu"}, {2, "click browser"}}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %#v want %#v", got, want)
	}
}

func TestParseSubtasksJSONFencedArray(t *testing.T) {
	content := "Here is the plan:\n```json\n[{\"id\":1,\"description\":\"a\"},{\"id\":2,\"description\":\"b\"}]\n```\nDone."
	got, err := parseSubtasksJSON(content)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 || got[0].Description != "a" || got[1].Description != "b" {
		t.Fatalf("got %#v", got)
	}
}

func TestParseSubtasksJSONWrappedObject(t *testing.T) {
	for _, key := range []string{"subtasks", "steps", "tasks"} {
		content := `{"` + key + `":[{"id":7,"description":"wrapped"}]}`
		got, err := parseSubtasksJSON(content)
		if err != nil {
			t.Fatal(err)
		}
		if len(got) != 1 || got[0].Id != 7 || got[0].Description != "wrapped" {
			t.Fatalf("key %s: got %#v", key, got)
		}
	}
}

func TestParseSubtasksJSONSingleObject(t *testing.T) {
	got, err := parseSubtasksJSON(`{"id":3,"description":"single"}`)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0] != (SubTask{3, "single"}) {
		t.Fatalf("got %#v", got)
	}
}

func TestParseSubtasksJSONBracketsAndBracesInStrings(t *testing.T) {
	content := `[{"id":1,"description":"click [Start] {menu}"},{"id":0,"description":"  "},{"description":"auto id"}]`
	got, err := parseSubtasksJSON(content)
	if err != nil {
		t.Fatal(err)
	}
	want := []SubTask{{1, "click [Start] {menu}"}, {2, "auto id"}}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %#v want %#v", got, want)
	}
}

func TestParseSubtasksJSONInvalid(t *testing.T) {
	if _, err := parseSubtasksJSON("not json at all"); err == nil {
		t.Fatal("expected error")
	}
}

func TestParseVerdictJSONRawObject(t *testing.T) {
	v, err := parseVerdictJSON(`{"isGoalAchieved":true,"description":"done","newPrompt":""}`)
	if err != nil {
		t.Fatal(err)
	}
	if !v.IsGoalAchieved || v.Description != "done" {
		t.Fatalf("got %#v", v)
	}
}

func TestParseVerdictJSONFencedObject(t *testing.T) {
	content := "```\n{\"isGoalAchieved\":false,\"description\":\"partial {not} done [yet]\",\"newPrompt\":\"continue\"}\n```"
	v, err := parseVerdictJSON(content)
	if err != nil {
		t.Fatal(err)
	}
	if v.IsGoalAchieved || v.NewPrompt != "continue" {
		t.Fatalf("got %#v", v)
	}
}

func TestParseVerdictJSONInvalid(t *testing.T) {
	if _, err := parseVerdictJSON("no object here"); err == nil {
		t.Fatal("expected error")
	}
}

func TestCreateJSONCompletionRetriesWhenContentIsEmpty(t *testing.T) {
	client := &fakeLLMClient{responses: []string{``, `{"isGoalAchieved":true,"description":"done","newPrompt":""}`}}
	access := fakeLLMAccess{client: client}

	content, err := createJSONCompletion(
		context.Background(),
		access,
		"test-provider",
		"test-model",
		"high",
		0.3,
		[]llm.Message{{Role: llm.RoleUser, Content: "verify"}},
		func(int) {},
		"testVerdict",
	)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if content == "" {
		t.Fatal("expected retry to return content")
	}
	if client.calls != 2 {
		t.Fatalf("expected 2 LLM calls (initial + retry), got %d", client.calls)
	}

	v, err := parseVerdictJSON(content)
	if err != nil {
		t.Fatalf("unexpected parse error: %v", err)
	}
	if !v.IsGoalAchieved {
		t.Fatal("expected parsed verdict to be achieved")
	}
}

func TestCreateJSONCompletionDoesNotRetryWhenContentIsPresent(t *testing.T) {
	client := &fakeLLMClient{responses: []string{`{"isGoalAchieved":false,"description":"partial","newPrompt":"continue"}`}}
	access := fakeLLMAccess{client: client}

	content, err := createJSONCompletion(
		context.Background(),
		access,
		"test-provider",
		"test-model",
		"high",
		0.3,
		[]llm.Message{{Role: llm.RoleUser, Content: "verify"}},
		func(int) {},
		"testVerdict",
	)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if content == "" {
		t.Fatal("expected content")
	}
	if client.calls != 1 {
		t.Fatalf("expected 1 LLM call, got %d", client.calls)
	}
}
