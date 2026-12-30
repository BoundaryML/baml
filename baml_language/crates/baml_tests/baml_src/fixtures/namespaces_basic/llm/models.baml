// llm namespace: defines Response, references root.fixtures.namespaces_basic.Config
class Response {
    text: string
    model: string
}

// Cross-namespace reference back to root
function MakeResponse(cfg: root.fixtures.namespaces_basic.Config) -> Response {
    Response { text: "ok", model: cfg.model }
}
