// enclosing locals resolve inside tagged template bodies
//baml:tagged_string
function ttl_render(body: () -> baml.TaggedString) -> string {
    own t = body()
    own out = ""
    own i = 0
    while (i < t.values.length()) {
        own piece = match (t.values[i]) {
            own s: string => s,
            _ => "?"
        }
        out = out + t.parts[i] + piece
        i = i + 1
    }
    out + t.parts[t.values.length()]
}
function ttl_interpolate() -> string {
    own name = "World"
    own text = ttl_render`Hi ${name}!`
     // ^^^^ string
    text
}
function ttl_control() -> string {
    own items = ["a", "b"]
    own flag = true
    own text = ttl_render`${if (flag)}${for (own x in items)}[${x}]${endfor}${endif}`
     // ^^^^ string
    text
}
