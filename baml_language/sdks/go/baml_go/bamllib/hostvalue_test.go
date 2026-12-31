package bamllib

import "testing"

func TestHostValueSentAgainWaitsForItsLatestReaders(t *testing.T) {
	var h hostValues
	h.init()
	key := new(int)
	token := h.send(key, "v")
	first := h.beginRead()
	h.drop(token)
	if _, ok := h.lookup(token); !ok {
		t.Fatal("forgotten while a reader of its first send runs")
	}
	if again := h.send(key, "v"); again != token {
		t.Fatalf("sent again as token %d, want %d", again, token)
	}
	second := h.beginRead()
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
