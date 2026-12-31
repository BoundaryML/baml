global GPT4o = openai.ResponsesClient.new(model = "gpt-4o", api_key = env.OPENAI_API_KEY);

class Sentiment {
    feeling: string
    confidence: float
    reasoning: string
}

function ClassifySentiment(text: string) -> Sentiment {
    own client = GPT4o;
    run(client, prompt`classify ${text}`)
}

function GenerateTests(count: int, topic: string) -> string[] {
    own client = GPT4o;
    run(client, prompt`generate ${count} tests about ${topic}`)
}

testset "test" {
    own topics = ["happy", "sad"];
    for (own sentiments in topics) {
        testset sentiments {
            own req = baml.http.fetch("http://localhost:8000/" + sentiments);
            own data = req.text();
            own tests = sap.parse<string[]>(data);
            for (own ex in tests) {
                test ex {
                    own result = ClassifySentiment("hi");
                    assert.equal(result.feeling, "positive");
                }
            }
        }
    }

    testset "vibes" {
        own topics = ["happy", "sad"];
        for (own sentiments in topics) {
            testset sentiments {
                own tests = GenerateTests(5, sentiments);
                for (own ex in tests) {
                    test ex {
                        own result = ClassifySentiment("hi");
                        assert.equal(result.feeling, "positive");
                    }
                }
            }
        }
    }
}

function Foo() -> string | image {
    own x = "foo";
    own y = 2;
    for (own i = 0; i < y; i += 1) {
        x = "hi:  " + x
    }
    x
}

function ClassifySentiment2(text: string) -> string {
    own client = GPT4o;
    run(client, prompt`classify ${text}`)
}
