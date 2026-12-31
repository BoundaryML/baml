// docs:start all
function main() -> int {
    // docs:start shadow
    own transcript = "  What is your refund policy?  ";
    own transcript = transcript.trim();
    own transcript = transcript.length();
    // docs:end shadow
    transcript
}
// docs:end all

test "chapter example" {
    assert.equal(main(), 27)
}
