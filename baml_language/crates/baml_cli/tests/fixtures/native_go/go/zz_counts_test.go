package sdk_test

// Runs after every other test (files run in name order): every count is
// back to zero.

import (
	"encoding/json"
	"testing"
)

// ------------------------------------------------------------ the counts

// Runs last (file order): after everything above, every count is back to
// zero once Go and BAML have collected: host functions, host values and
// handles Go holds, and the library's own handles, waiting host calls and
// calls in flight.
func TestEverythingReturnsToZero(t *testing.T) {
	l := lib(t)
	stats := func() map[string]any {
		var m map[string]any
		if err := json.Unmarshal(l.Stats(), &m); err != nil {
			t.Fatal(err)
		}
		return m
	}
	waitFor(t, "every count to return to zero", func() bool {
		s := stats()
		return l.HostFnCount() == 0 && l.HostValueCount() == 0 && l.HandleCount() == 0 &&
			s["handles"] == float64(0) && s["host_calls_waiting"] == float64(0) && s["calls_in_flight"] == float64(0)
	})
	t.Logf("host functions %d, host values %d, handles %d, library %v", l.HostFnCount(), l.HostValueCount(), l.HandleCount(), stats())
}

