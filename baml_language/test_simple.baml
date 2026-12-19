enum Color {
    Red,
    Green,
    Blue,
}

enum Status {
    Active,
    Inactive,
    Pending,
}

class Point {
    x int
    y int
}

class Person {
    name string
    age int
    active bool
}

class Container {
    items int[]
    metadata map<string, int>
}

function LiteralReturn() -> 1 {
    return 1;
}

function LetWidening() -> int {
    let x = 1;
    return x;
}

function AnnotatedLet() -> 1 {
    let x: 1 = 1;
    return x;
}

function StringWidening() -> string {
    let s = "hello";
    return s;
}

function WrongLiteral() -> 1 {
    return 2;
}

function StringLiteralReturn() -> "ok" {
    return "ok";
}

function StringLiteralMismatch() -> "ok" {
    return "fail";
}

function IntArith(a: int, b: int) -> int {
    return a + b;
}

function LiteralArith() -> int {
    let x = 1 + 10 * 10 - 5 / 2;
    x = x + 5;
    return x;
}

function FloatContamination(a: int, b: float) -> float {
    return a + b;
}

function Comparison(a: int, b: int) -> bool {
    return a < b;
}

function LogicalOps(a: bool, b: bool) -> bool {
    return a && b;
}

function StringConcat(a: string, b: string) -> string {
    return a + b;
}

function CompoundAssign() -> int {
    let x = 10;
    x += 5;
    return x;
}

function NegateInt(x: int) -> int {
    return -x;
}

function NegateFreshLiteral() -> int {
    let x = -42;
    return x;
}

function IfElseSame(cond: bool) -> int {
    if cond { 1 } else { 2 }
}

function IfElseWidened(cond: bool) -> int {
    let x = if cond { 1 } else { 2 };
    return x;
}

function IfNoElse(cond: bool) -> int? {
    if cond { 42 }
}

function BlockTailExpr() -> int {
    let x = {
        let a = 1;
        let b = 2;
        a + b
    };
    return x;
}

function NestedBlocks() -> string {
    let result = {
        let inner = {
            "hello"
        };
        inner
    };
    return result;
}

function UseEnum() -> Color {
    let c = Color.Red;
    return c;
}

function EnumInBlock() -> Color {
    let c = {
        let x = Color.Green;
        x
    };
    return c;
}

function BadEnumVariant() -> Color {
    return Color.Purple;
}

class Pair {
    first int
    second string

    function Swap(self) -> string {
        return self.second;
    }
}

function ReadField(p: Point) -> int {
    return p.x;
}

function BadField(p: Point) -> int {
    return p.z;
}

function MakeArray() -> int[] {
    return [1, 2, 3];
}

function EmptyArray() -> int[] {
    return [];
}

function MixedArray() -> string {
    let arr = [1, "two", 3];
    return "done";
}

function MakeMap() -> map<string, int> {
    return {"a": 1, "b": 2};
}

function IndexArray(arr: int[]) -> int {
    return arr[0];
}

function IndexMap(m: map<string, int>) -> int {
    return m["key"];
}

function Identity(x: int) -> int {
    return x;
}

function CallOther() -> int {
    return Identity(42);
}

type MyInt = int
type StringOrInt = string | int
type IntList = int[]
type Callback = (x: int) -> int throws never
type Nested = (x: int) -> ((y: int) -> int throws never) throws never

type Tree = int | Tree[]

function GetIdentity() -> (x: int) -> int {
    Identity
}

function MatchColor(c: Color) -> string {
    match (c) {
        Color.Red => "red",
        Color.Green => "green",
        Color.Blue => "blue",
    }
}

function MatchInt(x: int) -> string {
    match (x) {
        1 => "one",
        2 => "two",
        _ => "other",
    }
}

function WhileLoop() -> int {
    let x = 0;
    while x < 10 {
        x += 1;
    }
    return x;
}

function ForLoop() -> int {
    let sum = 0;
    for i in [1, 2, 3, 4, 5] {
        sum += i;
    }
    return sum;
}

function EarlyBreak() -> int {
    let x = 0;
    while true {
        x += 1;
        if x > 5 {
            break;
        }
    }
    return x;
}

function DeadCode() -> int {
    return 1;
    let x = 2;
}

function ReturnWrongType() -> int {
    return "hello";
}

function ReturnIntForString() -> string {
    return 42;
}

function AnnotatedLetMismatch() -> string {
    let x: string = 1;
    return x;
}

function ReturnUnion(cond: bool) -> int | string {
    if cond { 1 } else { "hello" }
}

function ReturnOptional(cond: bool) -> int? {
    if cond {
        return 42;
    }
    return null;
}

function UseContainer(c: Container) -> int {
    return c.items[0];
}

class Counter {
    value int

    function Increment(self) -> int {
        return self.value + 1;
    }

    function Reset(self) -> int {
        return 0;
    }
}

function WithAssert(x: int) -> int {
    assert x > 0;
    return x;
}

function EvolvingArray() -> int {
    let x = [];
    x.push(5);
    x.push(10);
    return x[0];
}

function EvolvingArrayMismatch() -> int {
    let x = [];
    x.push(5);
    x.push("oops");
    return x[0];
}

function ArrayIndexAssign() -> int {
    let x = [];
    x[0] = 42;
    x[1] = 100;
    return x[0];
}

function EvolvingMap() -> int {
    let m = {};
    m["a"] = 1;
    m["b"] = 2;
    return m["a"];
}

function EvolvingMapMismatch() -> int {
    let m = {};
    m["a"] = 1;
    m["b"] = "oops";
    return m["a"];
}

function AnnotatedArrayPush() -> int {
    let x: int[] = [];
    x.push(5);
    return x[0];
}

function AnnotatedArrayPushWrong() -> int {
    let x: int[] = [];
    x.push("oops");
    return x[0];
}


function UnannotatedArrayPushWrong() -> int {
    let x = [];
    if (true) {
      x.push("oops");
    }
    x.push(1);
    return x[0];
}

function Add1(x: int) -> int {
    return x + 1;
}

function Add2(x: int) -> int {
    return Add1(Add1(x));
}

function Add4(x: int) -> int {
    return Add2(Add2(x));
}

function IntToString(x: int) -> string {
    return "number";
}

function StringToLen(s: string) -> int {
    return 5;
}

function RoundTrip(x: int) -> int {
    return StringToLen(IntToString(x));
}


function ChainMismatch(x: int) -> string {
    return Add1(x);
}

function DeepChainMismatch(x: int) -> string {
    return Add4(x);
}


function MakePoint(x: int, y: int) -> Point {
    return Point { x: x, y: y };
}

function PointX(a: int, b: int) -> int {
    return MakePoint(a, b).x;
}

function PointSum(a: int, b: int) -> int {
    let p = MakePoint(a, b);
    return Add1(p.x) + Add1(p.y);
}

function MakePerson(n: string, a: int) -> Person {
    return Person { name: n, age: a, active: true };
}

function GetAge(n: string, a: int) -> int {
    return MakePerson(n, a).age;
}


function MakeIntArray(a: int, b: int, c: int) -> int[] {
    return [a, b, c];
}

function FirstElement(a: int, b: int, c: int) -> int {
    return MakeIntArray(a, b, c)[0];
}

function MakeConfig() -> map<string, int> {
    return {"a": 1, "b": 2};
}

function GetTimeout() -> int {
    return MakeConfig()["timeout"];
}


function PickColor(x: int) -> Color {
    if x > 0 { Color.Red } else { Color.Blue }
}

function ColorName(x: int) -> string {
    match (PickColor(x)) {
        Color.Red => "red",
        Color.Green => "green",
        Color.Blue => "blue",
    }
}


function Apply(f: (x: int) -> int, x: int) -> int {
    return f(x);
}

function ApplyTwice(f: (x: int) -> int, x: int) -> int {
    return Apply(f, Apply(f, x));
}

function UseApply() -> int {
    return Apply(Add1, 10);
}

function UseApplyTwice() -> int {
    return ApplyTwice(Add1, 10);
}

function BadApply() -> int {
    return Apply(IntToString, 10);
}


function MakeAdder(n: int) -> (x: int) -> int {
    Add1
}

function UseMakeAdder() -> int {
    let f = MakeAdder(5);
    return f(10);
}

function ImmediateCall() -> int {
    return MakeAdder(5)(10);
}


function Compose(
    f: (x: int) -> int,
    g: (x: int) -> int,
    x: int
) -> int {
    return f(g(x));
}

function UseCompose() -> int {
    return Compose(Add1, Add2, 0);
}


class Builder {
    count int
    label string

    function GetCount(self) -> int {
        return self.count;
    }

    function GetLabel(self) -> string {
        return self.label;
    }
}

function MakeBuilder(n: int, s: string) -> Builder {
    return Builder { count: n, label: s };
}

function BuilderCount(n: int) -> int {
    return MakeBuilder(n, "test").GetCount();
}

function BuilderToAdd(n: int) -> int {
    let b = MakeBuilder(n, "hello");
    return Add2(b.count);
}


function MakeContainer() -> Container {
    return Container {
        items: [10, 20, 30],
        metadata: {"count": 3, "max": 30},
    };
}

function ContainerFirst() -> int {
    return MakeContainer().items[0];
}

function ContainerMeta() -> int {
    return MakeContainer().metadata["count"];
}

function ContainerChain() -> int {
    let c = MakeContainer();
    return Add4(c.items[0]) + c.metadata["max"];
}


function Factorial(n: int) -> int {
    if n < 2 {
        return 1;
    }
    return n * Factorial(n - 1);
}

function Fibonacci(n: int) -> int {
    if n < 2 {
        return n;
    }
    return Fibonacci(n - 1) + Fibonacci(n - 2);
}


function IsEven(n: int) -> bool {
    if n == 0 { return true; }
    return IsOdd(n - 1);
}

function IsOdd(n: int) -> bool {
    if n == 0 { return false; }
    return IsEven(n - 1);
}


function Pipeline(x: int) -> string {
    let a = Add4(x);
    let b = MakePoint(a, a);
    let c = b.x + b.y;
    let d = IntToString(c);
    return d;
}

function CollectResults() -> int[] {
    let a = Add1(1);
    let b = Add2(2);
    let c = Add4(4);
    return [a, b, c];
}

function CollectAndUse() -> int {
    let results = CollectResults();
    return Add1(results[0]) + Add1(results[2]);
}


function BadFactorialCall() -> int {
    return Factorial("five");
}

function BadPipelineReturn() -> bool {
    return Pipeline(1);
}

function BadCollect() -> string[] {
    return CollectResults();
}


function EvolveFromCalls() -> int {
    let arr = [];
    arr.push(Add1(0));
    arr.push(Add2(0));
    arr.push(Add4(0));
    return arr[0];
}

function EvolveMismatchFromCall() -> int {
    let arr = [];
    arr.push(Add1(0));
    arr.push(IntToString(0));
    return arr[0];
}


function BranchCalls(cond: bool, x: int) -> int {
    if cond {
        Add1(x)
    } else {
        Add4(x)
    }
}

function BranchDifferentTypes(cond: bool, x: int) -> int | string {
    if cond {
        Add1(x)
    } else {
        IntToString(x)
    }
}


function MatchAndCall(c: Color) -> int {
    let base = match (c) {
        Color.Red => 10,
        Color.Green => 20,
        Color.Blue => 30,
    };
    return Add4(base);
}

function MatchCallChain(c: Color) -> int {
    match (c) {
        Color.Red => Add1(0),
        Color.Green => Add2(0),
        Color.Blue => Add4(0),
    }
}


function LoopWithCalls() -> int {
    let x = 0;
    let i = 0;
    while i < 5 {
        x = Add2(x);
        i += 1;
    }
    return x;
}

function LoopCollect() -> int {
    let results = [];
    let i = 0;
    while i < 3 {
        results.push(Add1(i));
        i += 1;
    }
    return results[0];
}


function DeepNest(x: int, y: int) -> int {
    return Add1(Add2(Add4(x))) + Add1(Add2(Add4(y)));
}

function CallInArrayInCall() -> int {
    let arr = [Add1(1), Add2(2), Add4(4)];
    return arr[0] + arr[1] + arr[2];
}

function CallInMap() -> map<string, int> {
    return {"a": Add1(0), "b": Add2(0), "c": Add4(0)};
}

function CallAsCondition(x: int) -> string {
    let x = if (Comparison(x, 10)) {
        return "less";
    } + 10;
    return "not less";
}

function CallInMatchScrutinee(x: int) -> string {
    match (PickColor(x)) {
        Color.Red => "warm",
        Color.Green => "cool",
        Color.Blue => "cool",
    }
}
