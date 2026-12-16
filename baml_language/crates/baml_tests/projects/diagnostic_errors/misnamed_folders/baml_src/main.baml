// Every folder with a name that cannot be a namespace is one error, shown at
// its first file. What cannot be resolved or typed because of it is not
// reported: `Client` and `provider` below would be.

function main(client: root.oauth.github.Client) -> int {
    let label: string = root.oauth.provider();
    root.tests.case() + root.nested.ai.model() + helper() + fixture()
}
