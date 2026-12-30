package sdk_test

// Generic functions and generic classes (../baml_src/generics.baml): the
// type arguments are Go's, stated at the call or inferred from the values,
// as with the default back end.

import (
	"context"
	"fmt"
	"reflect"
	"sync"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
)

func TestGenericFunctionsOfScalarsAndClasses(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GIdentity(ctx, int64(5)); err != nil || v != 5 {
		t.Fatalf("GIdentity int = %d, %v", v, err)
	}
	if v, err := baml_sdk.GIdentity(ctx, "five"); err != nil || v != "five" {
		t.Fatalf("GIdentity string = %q, %v", v, err)
	}
	person := baml_sdk.Person{Name: "Ada", Age: 36}
	if v, err := baml_sdk.GIdentity(ctx, person); err != nil || v != person {
		t.Fatalf("GIdentity Person = %#v, %v", v, err)
	}
	if v, err := baml_sdk.GIdentity(ctx, baml_sdk.MoodSad); err != nil || v != baml_sdk.MoodSad {
		t.Fatalf("GIdentity Mood = %v, %v", v, err)
	}
	if v, err := baml_sdk.GIdentity(ctx, 2.5); err != nil || v != 2.5 {
		t.Fatalf("GIdentity float = %v, %v", v, err)
	}
}

func TestGenericTypeParametersInContainers(t *testing.T) {
	ctx := context.Background()
	first, err := baml_sdk.GFirst(ctx, []string{"a", "b"})
	if err != nil || first == nil || *first != "a" {
		t.Fatalf("GFirst = %v, %v", first, err)
	}
	none, err := baml_sdk.GFirst(ctx, []int64{})
	if err != nil || none != nil {
		t.Fatalf("GFirst empty = %v, %v", none, err)
	}
	people, err := baml_sdk.GFirst(ctx, []baml_sdk.Person{{Name: "Bo", Age: 7}})
	if err != nil || people == nil || people.Name != "Bo" {
		t.Fatalf("GFirst Person = %v, %v", people, err)
	}
	values, err := baml_sdk.GValues(ctx, map[string]int64{"k": 4})
	if err != nil || !reflect.DeepEqual(values, []int64{4}) {
		t.Fatalf("GValues = %v, %v", values, err)
	}
	seven := int64(7)
	if v, err := baml_sdk.GMaybe(ctx, &seven); err != nil || v == nil || *v != 7 {
		t.Fatalf("GMaybe 7 = %v, %v", v, err)
	}
	if v, err := baml_sdk.GMaybe[int64](ctx, nil); err != nil || v != nil {
		t.Fatalf("GMaybe nil = %v, %v", v, err)
	}
	nested, err := baml_sdk.GIdentity(ctx, map[string][]baml_sdk.Person{"p": {{Name: "Cy", Age: 3}}})
	if err != nil || nested["p"][0].Name != "Cy" {
		t.Fatalf("GIdentity map of lists = %v, %v", nested, err)
	}
}

func TestGenericTypeParameterInAUnion(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GTag[int64](ctx, int64(5)); err != nil || v != "member" {
		t.Fatalf("GTag 5 = %q, %v", v, err)
	}
	if v, err := baml_sdk.GTag[int64](ctx, "a"); err != nil || v != "string a" {
		t.Fatalf("GTag a = %q, %v", v, err)
	}
	if v, err := baml_sdk.GTag[baml_sdk.Person](ctx, baml_sdk.Person{Name: "Di", Age: 1}); err != nil || v != "member" {
		t.Fatalf("GTag Person = %q, %v", v, err)
	}
}

// T | string with T = BoolOrInt: the arm brings the members int and bool;
// the library reads each value as the member it is, and its member numbers
// come back to the arm that has the member.
func TestGenericUnionArmInstantiatedAsAUnion(t *testing.T) {
	ctx := context.Background()
	cases := []struct {
		x    any
		kind string
	}{
		{baml_sdk.NewBoolOrIntFromInt(4), "int"},
		{baml_sdk.NewBoolOrIntFromBool(true), "bool"},
		{"s", "string"},
	}
	for _, c := range cases {
		if v, err := baml_sdk.GTagKind[baml_sdk.BoolOrInt](ctx, c.x); err != nil || v != c.kind {
			t.Fatalf("GTagKind %v = %q, %v; want %q", c.x, v, err, c.kind)
		}
		back, err := baml_sdk.GTagEcho[baml_sdk.BoolOrInt](ctx, c.x)
		if err != nil || back != c.x {
			t.Fatalf("GTagEcho %v = %#v, %v", c.x, back, err)
		}
	}
}

// T = *BoolOrInt: the union is nullable (one presence byte), with the same
// members.
func TestGenericUnionArmInstantiatedAsAnOptionalUnion(t *testing.T) {
	ctx := context.Background()
	four := baml_sdk.NewBoolOrIntFromInt(4)
	if v, err := baml_sdk.GTagKind[*baml_sdk.BoolOrInt](ctx, &four); err != nil || v != "int" {
		t.Fatalf("GTagKind &4 = %q, %v", v, err)
	}
	if v, err := baml_sdk.GTagKind[*baml_sdk.BoolOrInt](ctx, (*baml_sdk.BoolOrInt)(nil)); err != nil || v != "other" {
		t.Fatalf("GTagKind nil = %q, %v", v, err)
	}
	back, err := baml_sdk.GTagEcho[*baml_sdk.BoolOrInt](ctx, &four)
	if p, ok := back.(*baml_sdk.BoolOrInt); err != nil || !ok || p == nil || *p != four {
		t.Fatalf("GTagEcho &4 = %#v, %v", back, err)
	}
	if back, err := baml_sdk.GTagEcho[*baml_sdk.BoolOrInt](ctx, "s"); err != nil || back != "s" {
		t.Fatalf("GTagEcho s = %#v, %v", back, err)
	}
	if back, err := baml_sdk.GTagEcho[*baml_sdk.BoolOrInt](ctx, nil); err != nil || back != (*baml_sdk.BoolOrInt)(nil) {
		t.Fatalf("GTagEcho nil = %#v, %v", back, err)
	}
}

// T = any (stated as unknown, as Go must for an interface type): the
// member `unknown`, its values self-describing.
func TestGenericUnionArmInstantiatedAsUnknown(t *testing.T) {
	ctx := context.Background()
	unknown := baml_go.WithTypeArg("T", baml_go.UnknownBAMLType())
	for x, kind := range map[any]string{int64(3): "int", true: "bool", "s": "string"} {
		if v, err := baml_sdk.GTagKind[any](ctx, x, unknown); err != nil || v != kind {
			t.Fatalf("GTagKind %v = %q, %v; want %q", x, v, err, kind)
		}
		if back, err := baml_sdk.GTagEcho[any](ctx, x, unknown); err != nil || back != x {
			t.Fatalf("GTagEcho %v = %#v, %v", x, back, err)
		}
	}
}

func TestGenericClassesAsArgumentsAndResults(t *testing.T) {
	ctx := context.Background()
	box, err := baml_sdk.GWrap(ctx, baml_sdk.Person{Name: "Ed", Age: 2})
	if err != nil || box.Value.Name != "Ed" {
		t.Fatalf("GWrap = %#v, %v", box, err)
	}
	if v, err := baml_sdk.GUnwrap(ctx, baml_sdk.GBox[string]{Value: "in a box"}); err != nil || v != "in a box" {
		t.Fatalf("GUnwrap = %q, %v", v, err)
	}
	boxed, err := baml_sdk.GIdentity(ctx, baml_sdk.GBox[baml_sdk.GBox[int64]]{Value: baml_sdk.GBox[int64]{Value: 9}})
	if err != nil || boxed.Value.Value != 9 {
		t.Fatalf("GIdentity GBox[GBox[int64]] = %#v, %v", boxed, err)
	}
	pair, err := baml_sdk.GMakePair(ctx, int64(1), "one")
	if err != nil || pair.First != 1 || pair.Second != "one" {
		t.Fatalf("GMakePair = %#v, %v", pair, err)
	}
	swapped, err := baml_sdk.GSwap(ctx, pair)
	if err != nil || swapped.First != "one" || swapped.Second != 1 {
		t.Fatalf("GSwap = %#v, %v", swapped, err)
	}
	ten := int64(10)
	shapes := baml_sdk.GShapes[int64]{Item: 1, Items: []int64{1, 2}, ByKey: map[string]int64{"k": 3}, Maybe: &ten, Mixed: int64(4)}
	items, err := baml_sdk.GShapesItems(ctx, shapes)
	if err != nil || !reflect.DeepEqual(items, []int64{1, 2}) {
		t.Fatalf("GShapesItems = %v, %v", items, err)
	}
	same, err := baml_sdk.GIdentity(ctx, shapes)
	if err != nil || !reflect.DeepEqual(same, shapes) {
		t.Fatalf("GIdentity GShapes = %#v, %v", same, err)
	}
	intBox, err := baml_sdk.GIntBox(ctx)
	if err != nil || intBox.Value != 7 {
		t.Fatalf("GIntBox = %#v, %v", intBox, err)
	}
	if v, err := baml_sdk.GReadBox(ctx, baml_sdk.GBox[string]{Value: "read"}); err != nil || v != "read" {
		t.Fatalf("GReadBox = %q, %v", v, err)
	}
}

func TestMethodsOfGenericClasses(t *testing.T) {
	ctx := context.Background()
	stack := baml_sdk.GStack[int64]{Items: []int64{1, 2, 3}}
	top, err := stack.Peek(ctx)
	if err != nil || top == nil || *top != 3 {
		t.Fatalf("Peek = %v, %v", top, err)
	}
	if n, err := stack.Size(ctx); err != nil || n != 3 {
		t.Fatalf("Size = %d, %v", n, err)
	}
	empty := baml_sdk.GStack[string]{Items: []string{}}
	if top, err := empty.Peek(ctx); err != nil || top != nil {
		t.Fatalf("Peek empty = %v, %v", top, err)
	}
	made, err := baml_sdk.GStackOf(ctx, "only")
	if err != nil || !reflect.DeepEqual(made.Items, []string{"only"}) {
		t.Fatalf("GStackOf = %#v, %v", made, err)
	}
}

func TestGenericTypeParameterOnlyInTheResult(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GNone[int64](ctx); err != nil || v != nil {
		t.Fatalf("GNone[int64] = %v, %v", v, err)
	}
	if v, err := baml_sdk.GNone[baml_sdk.GBox[string]](ctx); err != nil || v != nil {
		t.Fatalf("GNone[GBox[string]] = %v, %v", v, err)
	}
}

func TestGenericFunctionsThatWait(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GSlow(ctx, "later", 5); err != nil || v != "later" {
		t.Fatalf("GSlow = %q, %v", v, err)
	}
	short, cancel := context.WithTimeout(ctx, 30*time.Millisecond)
	defer cancel()
	if _, err := baml_sdk.GSlow(short, int64(1), 5000); err != short.Err() {
		t.Fatalf("GSlow deadline = %v", err)
	}
}

func TestGenericFunctionsCallingBackIntoGo(t *testing.T) {
	ctx := context.Background()
	lengths, err := baml_sdk.GMap(ctx, []string{"a", "bcd"}, func(_ context.Context, s string) int64 { return int64(len(s)) })
	if err != nil || !reflect.DeepEqual(lengths, []int64{1, 3}) {
		t.Fatalf("GMap = %v, %v", lengths, err)
	}
	people, err := baml_sdk.GMap(ctx, []int64{3, 4}, func(_ context.Context, n int64) baml_sdk.Person {
		return baml_sdk.Person{Name: fmt.Sprint("p", n), Age: n}
	})
	if err != nil || len(people) != 2 || people[1].Name != "p4" || people[1].Age != 4 {
		t.Fatalf("GMap to Person = %v, %v", people, err)
	}
	boxes, err := baml_sdk.GMap(ctx, []baml_sdk.GBox[int64]{{Value: 1}}, func(_ context.Context, b baml_sdk.GBox[int64]) *string {
		s := fmt.Sprint(b.Value)
		return &s
	})
	if err != nil || len(boxes) != 1 || boxes[0] == nil || *boxes[0] != "1" {
		t.Fatalf("GMap of boxes = %v, %v", boxes, err)
	}
	twice, err := baml_sdk.GApplyTwice(ctx, int64(5), func(_ context.Context, n int64) int64 { return n * 3 })
	if err != nil || twice != 45 {
		t.Fatalf("GApplyTwice = %d, %v", twice, err)
	}
}

// Many goroutines, each instantiating several functions with several type
// arguments at once (sync and async calls).
func TestGenericCallsFromManyGoroutines(t *testing.T) {
	ctx := context.Background()
	var wg sync.WaitGroup
	errs := make(chan error, 64)
	for g := 0; g < 32; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				if v, err := baml_sdk.GIdentity(ctx, int64(g*100+i)); err != nil || v != int64(g*100+i) {
					errs <- fmt.Errorf("int %d: %d, %v", g, v, err)
					return
				}
				s := fmt.Sprint(g, "-", i)
				if v, err := baml_sdk.GIdentity(ctx, baml_sdk.GBox[string]{Value: s}); err != nil || v.Value != s {
					errs <- fmt.Errorf("box %d: %v, %v", g, v, err)
					return
				}
				if i%10 == 0 {
					if v, err := baml_sdk.GSlow(ctx, baml_sdk.Person{Name: s, Age: int64(i)}, 1); err != nil || v.Name != s {
						errs <- fmt.Errorf("slow %d: %v, %v", g, v, err)
						return
					}
				}
			}
		}(g)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Error(err)
	}
}

// A type argument Go cannot state (an interface) is refused before the
// call, as with the default back end.
func TestGenericTypeArgumentGoCannotState(t *testing.T) {
	ctx := context.Background()
	if _, err := baml_sdk.GIdentity[any](ctx, int64(1)); err == nil {
		t.Fatal("GIdentity[any] succeeded")
	}
}
