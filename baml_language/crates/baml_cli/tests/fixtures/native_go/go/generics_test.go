package sdk_test

// Generic functions and generic classes (../baml_src/generics.baml): the
// type arguments are Go's, stated at the call or inferred from the values.

import (
	"context"
	"fmt"
	"reflect"
	"sync"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
	"baml.local/sdk/baml_sdk/baml_go/bamllib"
)

func TestGenericFunctionsOfScalarsAndClasses(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GIdentity(ctx, int64(5)); err != nil || v != 5 {
		t.Fatalf("GIdentity int = %d, %v", v, err)
	}
	if v, err := baml_sdk.GIdentity(ctx, "five"); err != nil || v != "five" {
		t.Fatalf("GIdentity string = %q, %v", v, err)
	}
	person, err := baml_sdk.NewPerson(ctx, "Ada", 36)
	if err != nil {
		t.Fatal(err)
	}
	defer person.Close()
	if v, err := baml_sdk.GIdentity(ctx, person); err != nil || !v.Equal(person) {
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
	strList, err := baml_sdk.NewListRef[string](ctx, "a", "b")
	if err != nil {
		t.Fatal(err)
	}
	defer strList.Close()
	first, err := baml_sdk.GFirst(ctx, strList)
	if err != nil || first == nil || *first != "a" {
		t.Fatalf("GFirst = %v, %v", first, err)
	}
	emptyInts, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyInts.Close()
	none, err := baml_sdk.GFirst(ctx, emptyInts)
	if err != nil || none != nil {
		t.Fatalf("GFirst empty = %v, %v", none, err)
	}
	bo, err := baml_sdk.NewPerson(ctx, "Bo", 7)
	if err != nil {
		t.Fatal(err)
	}
	defer bo.Close()
	peopleList, err := baml_sdk.NewListRef[*baml_sdk.Person](ctx, bo)
	if err != nil {
		t.Fatal(err)
	}
	defer peopleList.Close()
	people, err := baml_sdk.GFirst(ctx, peopleList)
	if err != nil || people == nil || *people == nil {
		t.Fatalf("GFirst Person = %v, %v", people, err)
	}
	if n, err := (*people).Name(ctx); err != nil || n != "Bo" {
		t.Fatalf("GFirst Person.Name = %q, %v", n, err)
	}
	intMap, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"k": 4})
	if err != nil {
		t.Fatal(err)
	}
	defer intMap.Close()
	valuesRef, err := baml_sdk.GValues(ctx, intMap)
	if err != nil {
		t.Fatalf("GValues = %v", err)
	}
	defer valuesRef.Close()
	values, err := valuesRef.Slice(ctx, 0, 10)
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
	cy, err := baml_sdk.NewPerson(ctx, "Cy", 3)
	if err != nil {
		t.Fatal(err)
	}
	defer cy.Close()
	cyList, err := baml_sdk.NewListRef[*baml_sdk.Person](ctx, cy)
	if err != nil {
		t.Fatal(err)
	}
	defer cyList.Close()
	nestedIn, err := baml_sdk.NewMapRefFrom[string, *bamllib.ListRef[*baml_sdk.Person]](ctx, map[string]*bamllib.ListRef[*baml_sdk.Person]{"p": cyList})
	if err != nil {
		t.Fatal(err)
	}
	defer nestedIn.Close()
	nested, err := baml_sdk.GIdentity(ctx, nestedIn)
	if err != nil {
		t.Fatalf("GIdentity map of lists = %v", err)
	}
	gotList, ok, err := nested.Get(ctx, "p")
	if err != nil || !ok {
		t.Fatalf("nested.Get(p) = %v, %v, %v", gotList, ok, err)
	}
	gotCy, err := gotList.Get(ctx, 0)
	if err != nil {
		t.Fatal(err)
	}
	if n, err := gotCy.Name(ctx); err != nil || n != "Cy" {
		t.Fatalf("nested[p][0].Name = %q, %v", n, err)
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
	di, err := baml_sdk.NewPerson(ctx, "Di", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer di.Close()
	if v, err := baml_sdk.GTag[*baml_sdk.Person](ctx, di); err != nil || v != "member" {
		t.Fatalf("GTag Person = %q, %v", v, err)
	}
}

// T | string with T = BoolOrInt: the arm brings the members int and bool.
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

// T = *BoolOrInt: the union is nullable.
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
	ed, err := baml_sdk.NewPerson(ctx, "Ed", 2)
	if err != nil {
		t.Fatal(err)
	}
	defer ed.Close()
	box, err := baml_sdk.GWrap(ctx, ed)
	if err != nil {
		t.Fatalf("GWrap = %v", err)
	}
	defer box.Close()
	boxVal, err := box.Value(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if n, err := boxVal.Name(ctx); err != nil || n != "Ed" {
		t.Fatalf("GWrap.Value.Name = %q, %v", n, err)
	}
	strBox, err := baml_sdk.NewGBox[string](ctx, "in a box")
	if err != nil {
		t.Fatal(err)
	}
	defer strBox.Close()
	if v, err := baml_sdk.GUnwrap(ctx, strBox); err != nil || v != "in a box" {
		t.Fatalf("GUnwrap = %q, %v", v, err)
	}
	innerBox, err := baml_sdk.NewGBox[int64](ctx, 9)
	if err != nil {
		t.Fatal(err)
	}
	defer innerBox.Close()
	outerBox, err := baml_sdk.NewGBox[*baml_sdk.GBox[int64]](ctx, innerBox)
	if err != nil {
		t.Fatal(err)
	}
	defer outerBox.Close()
	boxed, err := baml_sdk.GIdentity(ctx, outerBox)
	if err != nil || !boxed.Equal(outerBox) {
		t.Fatalf("GIdentity GBox[GBox[int64]] = %#v, %v", boxed, err)
	}
	if iv, err := boxed.Value(ctx); err != nil {
		t.Fatal(err)
	} else if v, err := iv.Value(ctx); err != nil || v != 9 {
		t.Fatalf("GBox[GBox[int64]].Value.Value = %d, %v", v, err)
	}
	pair, err := baml_sdk.GMakePair(ctx, int64(1), "one")
	if err != nil {
		t.Fatalf("GMakePair = %v", err)
	}
	defer pair.Close()
	if f, _ := pair.First(ctx); f != 1 {
		t.Fatalf("pair.First = %d", f)
	}
	if s, _ := pair.Second(ctx); s != "one" {
		t.Fatalf("pair.Second = %q", s)
	}
	swapped, err := baml_sdk.GSwap(ctx, pair)
	if err != nil {
		t.Fatalf("GSwap = %v", err)
	}
	defer swapped.Close()
	if f, _ := swapped.First(ctx); f != "one" {
		t.Fatalf("swapped.First = %q", f)
	}
	if s, _ := swapped.Second(ctx); s != 1 {
		t.Fatalf("swapped.Second = %d", s)
	}
	ten := int64(10)
	sItems, _ := baml_sdk.NewListRef[int64](ctx, 1, 2)
	sMap, _ := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"k": 3})
	defer sItems.Close()
	defer sMap.Close()
	shapes, err := baml_sdk.NewGShapes[int64](ctx, 1, sItems, sMap, &ten, int64(4))
	if err != nil {
		t.Fatal(err)
	}
	defer shapes.Close()
	itemsRef, err := baml_sdk.GShapesItems(ctx, shapes)
	if err != nil {
		t.Fatalf("GShapesItems = %v", err)
	}
	items, err := itemsRef.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(items, []int64{1, 2}) {
		t.Fatalf("GShapesItems = %v, %v", items, err)
	}
	same, err := baml_sdk.GIdentity(ctx, shapes)
	if err != nil || !same.Equal(shapes) {
		t.Fatalf("GIdentity GShapes = %#v, %v", same, err)
	}
	intBox, err := baml_sdk.GIntBox(ctx)
	if err != nil {
		t.Fatalf("GIntBox = %v", err)
	}
	defer intBox.Close()
	if v, err := intBox.Value(ctx); err != nil || v != 7 {
		t.Fatalf("GIntBox.Value = %d, %v", v, err)
	}
	readBox, err := baml_sdk.NewGBox[string](ctx, "read")
	if err != nil {
		t.Fatal(err)
	}
	defer readBox.Close()
	if v, err := baml_sdk.GReadBox(ctx, readBox); err != nil || v != "read" {
		t.Fatalf("GReadBox = %q, %v", v, err)
	}
}

func TestMethodsOfGenericClasses(t *testing.T) {
	ctx := context.Background()
	stackItems, _ := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	defer stackItems.Close()
	stack, err := baml_sdk.NewGStack[int64](ctx, stackItems)
	if err != nil {
		t.Fatal(err)
	}
	defer stack.Close()
	top, err := stack.Peek(ctx)
	if err != nil || top == nil || *top != 3 {
		t.Fatalf("Peek = %v, %v", top, err)
	}
	if n, err := stack.Size(ctx); err != nil || n != 3 {
		t.Fatalf("Size = %d, %v", n, err)
	}
	emptyItems, _ := baml_sdk.NewListRef[string](ctx)
	defer emptyItems.Close()
	empty, err := baml_sdk.NewGStack[string](ctx, emptyItems)
	if err != nil {
		t.Fatal(err)
	}
	defer empty.Close()
	if top, err := empty.Peek(ctx); err != nil || top != nil {
		t.Fatalf("Peek empty = %v, %v", top, err)
	}
	made, err := baml_sdk.GStackOf(ctx, "only")
	if err != nil {
		t.Fatalf("GStackOf = %v", err)
	}
	defer made.Close()
	madeItems, err := made.Items(ctx)
	if err != nil {
		t.Fatal(err)
	}
	sl, err := madeItems.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(sl, []string{"only"}) {
		t.Fatalf("GStackOf.Items = %v, %v", sl, err)
	}
}

func TestGenericTypeParameterOnlyInTheResult(t *testing.T) {
	ctx := context.Background()
	if v, err := baml_sdk.GNone[int64](ctx); err != nil || v != nil {
		t.Fatalf("GNone[int64] = %v, %v", v, err)
	}
	if v, err := baml_sdk.GNone[*baml_sdk.GBox[string]](ctx); err != nil || v != nil {
		t.Fatalf("GNone[*GBox[string]] = %v, %v", v, err)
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
	inStrs, _ := baml_sdk.NewListRef[string](ctx, "a", "bcd")
	defer inStrs.Close()
	lengthsRef, err := baml_sdk.GMap(ctx, inStrs, func(_ context.Context, s string) int64 { return int64(len(s)) })
	if err != nil {
		t.Fatalf("GMap = %v", err)
	}
	defer lengthsRef.Close()
	lengths, err := lengthsRef.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(lengths, []int64{1, 3}) {
		t.Fatalf("GMap = %v, %v", lengths, err)
	}
	inInts, _ := baml_sdk.NewListRef[int64](ctx, 3, 4)
	defer inInts.Close()
	peopleRef, err := baml_sdk.GMap(ctx, inInts, func(inner context.Context, n int64) *baml_sdk.Person {
		p, err := baml_sdk.NewPerson(inner, fmt.Sprint("p", n), n)
		if err != nil {
			panic(err)
		}
		return p
	})
	if err != nil {
		t.Fatalf("GMap to Person = %v", err)
	}
	defer peopleRef.Close()
	people, err := peopleRef.Slice(ctx, 0, 10)
	if err != nil || len(people) != 2 {
		t.Fatalf("GMap to Person slice = %v, %v", people, err)
	}
	p1Name, _ := people[1].Name(ctx)
	p1Age, _ := people[1].Age(ctx)
	if p1Name != "p4" || p1Age != 4 {
		t.Fatalf("GMap to Person[1] = %q %d", p1Name, p1Age)
	}
	b1, _ := baml_sdk.NewGBox[int64](ctx, 1)
	defer b1.Close()
	boxList, _ := baml_sdk.NewListRef[*baml_sdk.GBox[int64]](ctx, b1)
	defer boxList.Close()
	boxesRef, err := baml_sdk.GMap(ctx, boxList, func(inner context.Context, b *baml_sdk.GBox[int64]) *string {
		v, _ := b.Value(inner)
		s := fmt.Sprint(v)
		return &s
	})
	if err != nil {
		t.Fatalf("GMap of boxes = %v", err)
	}
	defer boxesRef.Close()
	boxes, err := boxesRef.Slice(ctx, 0, 10)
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
				box, err := baml_sdk.NewGBox[string](ctx, s)
				if err != nil {
					errs <- fmt.Errorf("NewGBox %d: %v", g, err)
					return
				}
				v, err := baml_sdk.GIdentity(ctx, box)
				if err != nil {
					box.Close()
					errs <- fmt.Errorf("box %d: %v", g, err)
					return
				}
				val, err := v.Value(ctx)
				box.Close()
				if err != nil || val != s {
					errs <- fmt.Errorf("box.Value %d: %q, %v", g, val, err)
					return
				}
				if i%10 == 0 {
					p, err := baml_sdk.NewPerson(ctx, s, int64(i))
					if err != nil {
						errs <- fmt.Errorf("NewPerson %d: %v", g, err)
						return
					}
					vp, err := baml_sdk.GSlow(ctx, p, 1)
					if err != nil {
						p.Close()
						errs <- fmt.Errorf("slow %d: %v", g, err)
						return
					}
					pn, err := vp.Name(ctx)
					p.Close()
					if err != nil || pn != s {
						errs <- fmt.Errorf("slow.Name %d: %q, %v", g, pn, err)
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
