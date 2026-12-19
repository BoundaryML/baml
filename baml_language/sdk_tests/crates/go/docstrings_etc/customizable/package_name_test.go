package sdk_test

import (
	"os"
	"strings"
	"testing"

	"baml.local/sdk/docs_sdk"
	"baml.local/sdk/docs_sdk/reflect"
)

func Test_go_package_name_names_the_root_package(t *testing.T) {
	_ = docs_sdk.DocsDoc{}
	_ = docs_sdk.DocsPriorityHIGH
	_ = docs_sdk.BamlOptions{}
	_ = reflect.WithAlias

	contents, err := os.ReadFile("docs_sdk/invocation.go")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(contents), "\npackage docs_sdk\n") {
		t.Error("invocation.go does not declare the configured package")
	}
	if strings.Contains(string(contents), "baml_sdk") {
		t.Error("the renamed SDK still names baml_sdk")
	}
}
