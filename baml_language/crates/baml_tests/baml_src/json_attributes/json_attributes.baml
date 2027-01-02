// `@json` attributes: what a class reads and writes through `baml.json`, with
// no override and no arguments.

class UseDefault {
    type: "use-default",
}

@baml.json.OmitNulls
class ByoVpc {
    @baml.json.Rename(key = "private_subnet_ids")
    privateSubnets: string[],
    @baml.json.Rename(key = "security_group_ids")
    securityGroups: string[]?,
    type: "byo-vpc-aws",
    @baml.json.Rename(key = "vpc_id")
    vpcId: string,
}

class NetworkOther {
    type: "UNKNOWN",
    @baml.json.Fallback
    raw: map<string, json>,
}

type Network = UseDefault | ByoVpc | NetworkOther

@baml.json.OmitNulls
class Settings {
    network: Network?,
    name: string?,
}

class Config {
    id: string,
    type: string,
    @baml.json.Flatten
    mut extra: map<string, json>,
}

class Plain {
    a: string?,
}

enum Mode {
    @baml.json.Rename(key = "fast-mode")
    Fast
    Slow
}

class WithMode {
    mode: Mode,
}

class Both {
    @sap.Alias(name = "shown")
    @baml.json.Rename(key = "wire")
    value: string,
}

class NumberTag {
    code: 1,
}

class StringTag {
    code: "two",
}

class NumberFallback {
    code: 0,
    @baml.json.Fallback
    raw: map<string, json>,
}

@baml.json.OmitNulls
class FlatOmit {
    note: string?,
    @baml.json.Flatten
    extra: map<string, json>,
}

class Plain2 {
    id: string,
}

class FlattenFirst {
    @baml.json.Flatten
    extra: map<string, json>,
    @baml.json.Rename(key = "extra")
    id: string,
}

class FlattenLast {
    @baml.json.Rename(key = "extra")
    id: string,
    @baml.json.Flatten
    extra: map<string, json>,
}

class TaggedScope {
    role: "admin",
    type: "manager",
}

class OtherScope {
    type: "UNKNOWN",
    @baml.json.Fallback
    raw: map<string, json>,
}

type Scope = TaggedScope | OtherScope

class Storage {
    service: "s3",
    type: "storage",
}

class Queue {
    service: "sqs",
    type: "storage",
}

class Ai {
    type: "ai",
}

class BindingOther {
    type: "UNKNOWN",
    @baml.json.Fallback
    raw: map<string, json>,
}

type AnyBinding = Storage | Queue | Ai | BindingOther

function binding(text: string) -> string {
    own read = baml.json.decode<AnyBinding>(text) catch (e) {
        baml.json.DecodeError => return "error",
        baml.json.ParseError => return "parse error",
    };
    own parsed = baml.json.to<AnyBinding>(baml.json.parse(text)) catch (e) {
        baml.json.DecodeError => return "error",
        baml.json.ParseError => return "parse error",
    };
    match (parsed) {
        borrow b: Storage => {}
        borrow b: Queue => {}
        borrow b: Ai => {}
        borrow b: BindingOther => {}
    }
    match (read) {
        borrow b: Storage => "s3",
        borrow b: Queue => "sqs",
        borrow b: Ai => "ai",
        borrow b: BindingOther => "other",
    }
}

@baml.json.OmitNulls
class Binding {
    region: json,
    bucket: json?,
}

function read_network(text: string) -> Network throws baml.json.ParseError | baml.json.DecodeError {
    baml.json.decode<Network>(text)
}

function kind(text: string) -> string {
    own network = read_network(text) catch (e) {
        baml.json.DecodeError => return "error",
        baml.json.ParseError => return "parse error",
    };
    match (network) {
        borrow n: ByoVpc => "byo " + n.vpcId,
        borrow n: UseDefault => "default",
        borrow n: NetworkOther => "other " + n.type,
    }
}

function out(value: unknown) -> string throws baml.json.SerializationError {
    baml.json.stringify(value)
}

testset "json attributes" {
    test "known tag at the root reads renamed keys" {
        assert.equal(kind(`{"type":"byo-vpc-aws","vpc_id":"v","private_subnet_ids":["a"]}`), "byo v");
        assert.equal(kind(`{"type":"use-default"}`), "default");
    }
    test "unknown tag is the fallback" {
        assert.equal(kind(`{"type":"future","foo":1}`), "other UNKNOWN");
    }
    test "an object with no tag is an error" {
        assert.equal(kind(`{"kind":"no type"}`), "error");
        assert.equal(kind(`{"type":1}`), "error");
    }
    test "a known tag that does not decode is an error" {
        assert.equal(kind(`{"type":"byo-vpc-aws","vpc_id":"v"}`), "error");
    }
    test "the declared name is not a key" {
        assert.equal(kind(`{"type":"byo-vpc-aws","vpcId":"v","privateSubnets":[]}`), "error");
    }
    test "the fallback writes what it read" {
        own text = `{"foo":1,"type":"future"}`;
        assert.equal(out(read_network(text)), text);
    }
    test "omit nulls and renames write" {
        own n = ByoVpc { privateSubnets: ["a"], securityGroups: null, type: "byo-vpc-aws", vpcId: "v" };
        assert.equal(out(n), `{"private_subnet_ids":["a"],"type":"byo-vpc-aws","vpc_id":"v"}`);
    }
    test "omit nulls is the class's own" {
        assert.equal(out(Plain { a: null }), `{"a":null}`);
        assert.equal(out(Settings { network: null, name: "x" }), `{"name":"x"}`);
    }
    test "a flattened class in a union is not skipped" {
        own c = baml.json.decode<Config | Plain2>(`{"id":"i","type":"t","a":1}`);
        match (c) {
            borrow c: Config => { assert.equal(c.extra.length(), 1); }
            borrow p: Plain2 => { assert.equal(p.id, "not this member"); }
        }
    }
    test "a flatten field shares no key with a renamed field" {
        assert.equal(out(FlattenFirst { extra: {"a": 1}, id: "i" }), `{"a":1,"extra":"i"}`);
        assert.equal(out(FlattenLast { id: "i", extra: {"a": 1} }), `{"extra":"i","a":1}`);
    }
    test "only the tag decides: a wrong literal elsewhere fails as that member" {
        own wrong = baml.json.decode<Scope>(`{"type":"manager","role":"viewer"}`) catch (e) {
            baml.json.DecodeError => TaggedScope { role: "admin", type: "manager" },
            baml.json.ParseError => OtherScope { type: "UNKNOWN", raw: {} },
        };
        match (wrong) {
            borrow t: TaggedScope => { assert.equal(t.role, "admin"); }
            borrow o: OtherScope => { assert.equal(o.type, "this is not an unknown member"); }
        }
    }
    test "a second tag is read when the first leaves several members" {
        assert.equal(binding(`{"type":"storage","service":"s3"}`), "s3");
        assert.equal(binding(`{"type":"storage","service":"sqs"}`), "sqs");
        assert.equal(binding(`{"type":"storage","service":"minio"}`), "other");
        assert.equal(binding(`{"type":"future"}`), "other");
        assert.equal(binding(`{"type":"ai","service":"anything"}`), "ai");
    }
    test "a second tag that is missing or of the wrong kind is an error" {
        assert.equal(binding(`{"type":"storage"}`), "error");
        assert.equal(binding(`{"type":"storage","service":5}`), "error");
        assert.equal(binding(`{"type":"storage","service":null}`), "error");
    }
    test "a flatten map is a copy that refuses a cycle" {
        own src = baml.json.parse(`{"id":"i","type":"t","n":{"a":1}}`);
        own c = baml.json.to<Config>(src);
        match (borrow mut c.extra["n"]) {
            borrow mut m: map<string, json> => { m["a"] = 2; }
            _ => {}
        }
        assert.equal(baml.json.stringify(src), `{"id":"i","type":"t","n":{"a":1}}`);
    }
    test "a tag of the fallback's kind reaches the fallback" {
        own read = baml.json.decode<StringTag | NumberFallback>(`{"code":2}`);
        match (read) {
            borrow s: StringTag => { assert.equal(s.code, "not this member"); }
            borrow n: NumberFallback => { assert.equal(n.raw.length(), 1); }
        }
    }
    test "a flatten key beside an omitted field is written" {
        assert.equal(out(FlatOmit { note: null, extra: {"note": "x", "b": 1} }), `{"note":"x","b":1}`);
    }
    test "null in a json field is a value" {
        assert.equal(out(Binding { region: null, bucket: null }), `{"region":null}`);
    }
    test "a union inside a class" {
        own s = baml.json.decode<Settings>(`{"network":{"type":"future"}}`);
        assert.equal(out(s), `{"network":{"type":"future"}}`);
    }
    test "flatten reads and writes" {
        own text = `{"id":"i","type":"t","a":{"k":1},"b":null}`;
        own c = baml.json.decode<Config>(text);
        assert.equal(c.extra.length(), 2);
        assert.equal(out(c), text);
    }
    test "to reads the same as decode" {
        own c = baml.json.to<Config>(baml.json.parse(`{"id":"i","type":"t","a":1}`));
        assert.equal(c.extra.length(), 1);
    }
    test "a declared field beats a flattened key" {
        own c = Config { id: "real", type: "t", extra: {"id": "from-extra", "b": 1} };
        assert.equal(out(c), `{"id":"real","type":"t","b":1}`);
    }
    test "enum rename" {
        assert.equal(out(WithMode { mode: Mode.Fast }), `{"mode":"fast-mode"}`);
        assert.equal(baml.json.decode<WithMode>(`{"mode":"fast-mode"}`).mode, Mode.Fast);
    }
    test "rename beats alias" {
        assert.equal(out(Both { value: "x" }), `{"wire":"x"}`);
        own aliased = baml.json.stringify(Both { value: "x" }, naming = baml.json.Naming.Aliased);
        assert.equal(aliased, `{"wire":"x"}`);
    }
}
