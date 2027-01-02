function DestructureQualifiedLet() -> int {
    own response = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response {
        text: "ok",
        score: 41
    };

    own root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response { score } = response;
    score
}

function DestructureQualifiedMatch() -> int {
    own response = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response {
        text: "ok",
        score: 42
    };

    match (response) {
        root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response { score: 0 } => 0,
        root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response { score: borrow matched } => matched
    }
}

function TypePatternQualifiedLet() -> int {
    own response: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response {
        text: "ok",
        score: 43
    };

    response.score
}

function TypePatternQualifiedMatch() -> int {
    own response = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response {
        text: "ok",
        score: 44
    };

    match (response) {
        root.fixtures.patterns_class_destructure_namespaces.llm.openai.Response => response.score
    }
}

function GenericDestructureQualifiedLet() -> int {
    own boxed: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> {
        value: 49
    };

    own root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> { value } = boxed;
    value
}

function GenericTypePatternQualifiedMatch() -> int {
    own boxed: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> | root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<string> = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> {
        value: 50
    };

    match (boxed) {
        root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<string> => 0,
        root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> => 50
    }
}

function DeepGenericDestructureQualifiedLet() -> int {
    own outer: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Outer<int> = root.fixtures.patterns_class_destructure_namespaces.llm.openai.Outer<int> {
        inner: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> { value: 52 }
    };

    own root.fixtures.patterns_class_destructure_namespaces.llm.openai.Outer<int> {
        inner: root.fixtures.patterns_class_destructure_namespaces.llm.openai.Box<int> { value }
    } = outer;
    value
}
