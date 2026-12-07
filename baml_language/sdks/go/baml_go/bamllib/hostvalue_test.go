package bamllib

import "testing"

// A host value sent again and dropped again after its first fall to zero is
// forgotten once the readers of its latest fall are done, not those of the
// first (CodeRabbit on pull request 5873).
func TestHostValueSentAgainWaitsForItsLatestReaders(t *testing.T) {
	var h hostValues
	h.init()
	key := new(int)
	token := h.send(key, "v")
	first := h.beginRead() // reads bytes naming the first send
	h.drop(token)
	if _, ok := h.lookup(token); !ok {
		t.Fatal("forgotten while a reader of its first send runs")
	}
	if again := h.send(key, "v"); again != token {
		t.Fatalf("sent again as token %d, want %d", again, token)
	}
	second := h.beginRead() // reads bytes naming the second send
	h.drop(token)
	h.endRead(first)
	if _, ok := h.lookup(token); !ok {
		t.Fatal("forgotten when the first send's readers finished, while a reader of the second runs")
	}
	h.endRead(second)
	if n := h.count(); n != 0 {
		t.Fatalf("%d host values held after every reader finished, want 0", n)
	}
}
