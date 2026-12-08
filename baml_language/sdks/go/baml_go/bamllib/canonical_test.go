package bamllib

import (
	"encoding/json"
	"math/rand"
	"os"
	"testing"
)

// The library's own cases: each union lists its members in the canonical
// order; any shuffle of them sorts back to it.
func TestCanonicalOrderMatchesTheLibrary(t *testing.T) {
	raw, err := os.ReadFile("../../../../crates/bex2_boundary/tests/fixtures/union_order.json")
	if err != nil {
		t.Fatal(err)
	}
	var file struct {
		Cases []struct {
			Name    string            `json:"name"`
			Members []json.RawMessage `json:"members"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(raw, &file); err != nil {
		t.Fatal(err)
	}
	if len(file.Cases) == 0 {
		t.Fatal("no cases")
	}
	r := rand.New(rand.NewSource(1))
	for _, c := range file.Cases {
		members := make([]*TypeNode, len(c.Members))
		for i, m := range c.Members {
			members[i] = new(TypeNode)
			if err := json.Unmarshal(m, members[i]); err != nil {
				t.Fatalf("%s: %v", c.Name, err)
			}
		}
		for round := 0; round < 20; round++ {
			shuffled := make([]int, len(members))
			for i := range shuffled {
				shuffled[i] = i
			}
			r.Shuffle(len(shuffled), func(i, j int) { shuffled[i], shuffled[j] = shuffled[j], shuffled[i] })
			view := make([]*TypeNode, len(members))
			for i, index := range shuffled {
				view[i] = members[index]
			}
			for want, index := range canonicalOrder(nil, view) {
				if got := shuffled[index]; got != want {
					t.Fatalf("%s: member %d sorted to place %d (order %v)", c.Name, got, want, shuffled)
				}
			}
		}
	}
}
