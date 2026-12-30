# BAML Go runtime

This is the source of the read-only
[`github.com/boundaryml/baml-go`](https://github.com/BoundaryML/baml-go)
module mirror. Changes land in the BAML monorepo and release automation copies
this directory to the mirror with an immutable `v<language-version>` tag.

Generated Go SDKs use this module for the Go types they share: media, literals,
tuples, unions, host values, call options and errors. It loads no native code
and needs no cgo.

BAML functions run in a library that `baml build --shared` compiles from the
project. Generated code loads and calls that library through the nested module
in [`bamllib`](./bamllib), `github.com/boundaryml/baml-go/bamllib`.

## Local development

```bash
go vet ./... && go test ./...
(cd bamllib && go vet ./... && go test ./...)
```
