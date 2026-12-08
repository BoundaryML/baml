// Demo: use Gemini on Vertex AI with GOOGLE_CLOUD_PROJECT and
// GOOGLE_CLOUD_LOCATION set and Application Default Credentials configured.
const Vertex = google.VertexClient.new(model = "gemini-3.5-flash");

function GreetVertex(name: string) -> string {
    client: Vertex
    prompt: `Say hello to ${name} in exactly one short sentence.`
}

function main() -> string {
    GreetVertex("BAML")
}
