module github.com/boundaryml/baml-go/bamllib

go 1.25.0

require (
	github.com/boundaryml/baml-go v0.0.0
	github.com/ebitengine/purego v0.11.3
)

require google.golang.org/protobuf v1.36.6 // indirect

replace github.com/boundaryml/baml-go => ../
