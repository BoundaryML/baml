package baml_go

import (
	"sync"
	"testing"

	"github.com/boundaryml/baml-go/internal/cffi"
)

func registeredHostValueCount() int {
	hostValues.Lock()
	defer hostValues.Unlock()
	return len(hostValues.table)
}

func TestHostCallableTransactionRollbackAndRuntimeReleaseAreExact(t *testing.T) {
	input := HostCallable(
		func(HostCallArguments) (Input, error) { return String("ok"), nil },
		FunctionBAMLType(nil, PrimitiveBAMLType(StringType), NeverBAMLType()),
	)
	transaction := &inputTransaction{}
	encoded, err := input.encodeValue(transaction)
	if err != nil {
		t.Fatal(err)
	}
	handle := encoded.GetHandle()
	if handle == nil || handle.HandleType != cffi.BamlHandleType_HOST_VALUE_CALLABLE || handle.Key == 0 {
		t.Fatalf("host callable handle = %#v", handle)
	}
	if _, ok := lookupHostObject(handle.Key); !ok {
		t.Fatal("registered callback is missing before rollback")
	}
	transaction.rollback()
	if _, ok := lookupHostObject(handle.Key); ok {
		t.Fatal("rollback leaked registered callback")
	}

	transaction = &inputTransaction{}
	encoded, err = input.encodeValue(transaction)
	if err != nil {
		t.Fatal(err)
	}
	handle = encoded.GetHandle()
	transaction.commit()
	transaction.rollback()
	if _, ok := lookupHostObject(handle.Key); !ok {
		t.Fatal("committed callback was released by transaction rollback")
	}
	releaseHostValue(handle.Key, 1)
	if _, ok := lookupHostObject(handle.Key); ok {
		t.Fatal("runtime release did not remove callback")
	}
	// A release of a key no longer registered is ignored.
	releaseHostValue(handle.Key, 1)
}

func TestHostCallableRegistrationIsConcurrent(t *testing.T) {
	const count = 64
	keys := make(chan uint64, count)
	var wait sync.WaitGroup
	for range count {
		wait.Add(1)
		go func() {
			defer wait.Done()
			keys <- registerHostCallable(func(HostCallArguments) (Input, error) {
				return NullInput(Null{}), nil
			})
		}()
	}
	wait.Wait()
	close(keys)
	seen := make(map[uint64]struct{}, count)
	for key := range keys {
		if key == 0 {
			t.Fatal("registered zero host-value key")
		}
		if _, duplicate := seen[key]; duplicate {
			t.Fatalf("duplicate host-value key %d", key)
		}
		seen[key] = struct{}{}
		releaseHostValue(key, 1)
	}
}

func TestNilHostCallableDoesNotRegister(t *testing.T) {
	baseline := registeredHostValueCount()
	transaction := &inputTransaction{}
	if _, err := HostCallable(nil, FunctionBAMLType(nil, PrimitiveBAMLType(StringType), NeverBAMLType())).encodeValue(transaction); err == nil {
		t.Fatal("nil host callable unexpectedly encoded")
	}
	transaction.rollback()
	if got := registeredHostValueCount(); got != baseline {
		t.Fatalf("nil host callable changed registry size: got %d, want %d", got, baseline)
	}
}
