package baml_go

import (
	"encoding/json"
	"testing"

	"github.com/boundaryml/baml-go/internal/cffi"
)

func TestPromptPortablePayloadCanBeDecodedPersistedAndReentered(t *testing.T) {
	outbound := Value{value: &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_PromptAstValue{
		PromptAstValue: &cffi.BamlValuePromptAst{Value: &cffi.BamlValuePromptAst_Simple{
			Simple: &cffi.BamlValuePromptAstSimple{Value: &cffi.BamlValuePromptAstSimple_String_{String_: "hello"}},
		}},
	}}}
	prompt, err := outbound.Prompt()
	if err != nil {
		t.Fatal(err)
	}
	persisted, err := json.Marshal(prompt)
	if err != nil {
		t.Fatal(err)
	}
	var restored Prompt
	if err := json.Unmarshal(persisted, &restored); err != nil {
		t.Fatal(err)
	}

	encoded, _, err := encodeInputs(map[string]Input{"prompt": restored.BAMLInput()})
	if err != nil {
		t.Fatal(err)
	}
	got := encoded["prompt"].GetPromptAstValue().GetSimple().GetString_()
	if got != "hello" || encoded["prompt"].GetHandle() != nil {
		t.Fatalf("portable prompt = %q / handle %#v", got, encoded["prompt"].GetHandle())
	}
}
