const Vertex = google.VertexClient.new(model = "gemini-3.5-flash");

function GreetVertex(name: string) -> string {
    client: Vertex
    prompt: `Say hello to ${name} in exactly one short sentence.`
}

function main() -> string {
    GreetVertex("BAML")
}
