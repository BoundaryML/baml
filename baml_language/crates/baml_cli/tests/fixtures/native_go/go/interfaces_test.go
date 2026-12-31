package sdk_test

// Methods of interface implementations (../baml_src/interfaces.baml): a
// plain Go method where BAML calls it without `upcast`, the view
// (AsAnimal(), BAML's `upcast<Animal>()`) always, as the shared model
// decides (review/interface-methods.md).

import (
	"context"
	"io"
	"net"
	"reflect"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func hasMethod(value any, name string) bool {
	_, ok := reflect.TypeOf(value).MethodByName(name)
	return ok
}

// An own method and one interface give `speak`: the plain name is the own
// method; the Animal one is reached through the view. `greet` is the
// interface's default, plain.
func TestAnOwnMethodKeepsThePlainName(t *testing.T) {
	ctx := context.Background()
	dog, err := baml_sdk.NewDog(ctx, "Rex")
	if err != nil {
		t.Fatal(err)
	}
	defer dog.Close()
	if got, err := dog.Speak(ctx); err != nil || got != "own Rex" {
		t.Fatalf("dog.Speak = %q, %v", got, err)
	}
	if got, err := dog.AsAnimal().Speak(ctx); err != nil || got != "woof Rex" {
		t.Fatalf("dog.AsAnimal().Speak = %q, %v", got, err)
	}
	if got, err := dog.Greet(ctx, "Ann"); err != nil || got != "hello Ann, woof Rex" {
		t.Fatalf("dog.Greet (the default) = %q, %v", got, err)
	}
	if got, err := dog.AsAnimal().Greet(ctx, "Ann"); err != nil || got != "hello Ann, woof Rex" {
		t.Fatalf("dog.AsAnimal().Greet = %q, %v", got, err)
	}
}

// Two interfaces give `speak`: BAML refuses `cyborg.speak()`, so Go has no
// plain Speak; each view reaches its own.
func TestTwoInterfacesGiveTheNameOnlyViews(t *testing.T) {
	ctx := context.Background()
	cyborg, err := baml_sdk.NewCyborg(ctx, 7)
	if err != nil {
		t.Fatal(err)
	}
	defer cyborg.Close()
	if hasMethod(cyborg, "Speak") {
		t.Fatal("Cyborg has a plain Speak")
	}
	if got, err := cyborg.AsAnimal().Speak(ctx); err != nil || got != "animal 7" {
		t.Fatalf("cyborg.AsAnimal().Speak = %q, %v", got, err)
	}
	if got, err := cyborg.AsRobot().Speak(ctx); err != nil || got != "beep 7" {
		t.Fatalf("cyborg.AsRobot().Speak = %q, %v", got, err)
	}
	if got, err := cyborg.Greet(ctx, "Ann"); err != nil || got != "cyborg greets Ann" {
		t.Fatalf("cyborg.Greet = %q, %v", got, err)
	}
}

// One generic interface implemented twice: a view per instantiation, named
// with its argument, and no plain method.
func TestOneInterfaceImplementedTwice(t *testing.T) {
	ctx := context.Background()
	num, err := baml_sdk.NewNum(ctx, 4)
	if err != nil {
		t.Fatal(err)
	}
	defer num.Close()
	if hasMethod(num, "Into") {
		t.Fatal("Num has a plain Into")
	}
	text, err := num.AsIntoString().Into(ctx)
	var _ string = text
	if err != nil || text != "n=4" {
		t.Fatalf("num.AsIntoString().Into = %q, %v", text, err)
	}
	n, err := num.AsIntoInt().Into(ctx)
	var _ int64 = n
	if err != nil || n != 40 {
		t.Fatalf("num.AsIntoInt().Into = %d, %v", n, err)
	}
}

// A generic implementor: Crate[T]'s methods go through the library's
// instantiation.
func TestAGenericImplementor(t *testing.T) {
	ctx := context.Background()
	ints, err := baml_sdk.NewCrate[int64](ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer ints.Close()
	if got, err := ints.Into(ctx); err != nil || got != 5 {
		t.Fatalf("Crate[int64].Into = %d, %v", got, err)
	}
	if got, err := ints.AsInto().Into(ctx); err != nil || got != 5 {
		t.Fatalf("Crate[int64].AsInto().Into = %d, %v", got, err)
	}
	strs, err := baml_sdk.NewCrate[string](ctx, "s")
	if err != nil {
		t.Fatal(err)
	}
	defer strs.Close()
	if got, err := strs.Into(ctx); err != nil || got != "s" {
		t.Fatalf("Crate[string].Into = %q, %v", got, err)
	}
	if got, err := ints.Speak(ctx); err != nil || got != "crate" {
		t.Fatalf("Crate.Speak = %q, %v", got, err)
	}
	var animal baml_sdk.AnimalView = ints.AsAnimal()
	if got, err := animal.Greet(ctx, "Bo"); err != nil || got != "hello Bo, crate" {
		t.Fatalf("Crate.AsAnimal().Greet = %q, %v", got, err)
	}
}

// An iterator: `next` is plain, and the view is the standard library's.
// Countdown is a live handle in Bridge3, so `next` advances it in place.
func TestAnIteratorFromGo(t *testing.T) {
	ctx := context.Background()
	countdown, err := baml_sdk.MakeCountdown(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer countdown.Close()
	first, err := countdown.Next(ctx)
	if v, ok := first.(baml_sdk.DoneOrIntInt); err != nil || !ok || v.Value != 3 {
		t.Fatalf("countdown.Next = %#v, %v", first, err)
	}
	allRef, err := countdown.Collect(ctx)
	if err != nil {
		t.Fatalf("countdown.Collect = %v", err)
	}
	defer allRef.Close()
	all, err := allRef.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(all, []int64{2, 1}) {
		t.Fatalf("countdown.Collect = %v, %v", all, err)
	}
	countdown2, err := baml_sdk.MakeCountdown(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer countdown2.Close()
	viaViewRef, err := countdown2.AsIterator().Collect(ctx)
	if err != nil {
		t.Fatalf("countdown.AsIterator().Collect = %v", err)
	}
	defer viaViewRef.Close()
	viaView, err := viaViewRef.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(viaView, []int64{3, 2, 1}) {
		t.Fatalf("countdown.AsIterator().Collect = %v, %v", viaView, err)
	}
	emptyCd, err := baml_sdk.NewCountdown(ctx, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyCd.Close()
	empty, err := emptyCd.Next(ctx)
	if _, done := empty.(baml_sdk.DoneOrIntDone); err != nil || !done {
		t.Fatalf("an empty countdown's Next = %#v, %v", empty, err)
	}
}

// A standard-library class: `read` from its `baml.io.Read` block, `write`
// the default of `baml.io.Write`, against a Go server.
func TestTcpStreamReadAndWrite(t *testing.T) {
	ctx := context.Background()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	received := make(chan string, 1)
	go func() {
		conn, err := listener.Accept()
		if err != nil {
			received <- err.Error()
			return
		}
		defer conn.Close()
		if _, err := conn.Write([]byte("hello from Go")); err != nil {
			received <- err.Error()
			return
		}
		buf := make([]byte, 64)
		n, err := io.ReadAtLeast(conn, buf, len("ping"))
		if err != nil {
			received <- err.Error()
			return
		}
		received <- string(buf[:n])
	}()
	stream, err := baml_sdk.TcpOpen(ctx, listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	data, err := stream.Read(ctx, 64)
	if err != nil || data == nil || string(*data) != "hello from Go" {
		t.Fatalf("stream.Read = %v, %v", data, err)
	}
	if n, err := stream.AsWrite().Write(ctx, baml.NewStringOrUint8ArrayFromString("ping")); err != nil || n != 4 {
		t.Fatalf("stream.AsWrite().Write = %d, %v", n, err)
	}
	if got := <-received; got != "ping" {
		t.Fatalf("the Go server read %q", got)
	}
}
