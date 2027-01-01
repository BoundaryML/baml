package bamllib

import "fmt"

// forwardHeld is what a BAML error made from library bytes keeps besides
// the raw Format v7 slot bytes: the host values and handles it carries so a
// callback that returns the error can forward it unchanged.
type forwardHeld struct {
	values  []heldValue
	handles []*Handle
}

// forwardSlot converts a single Format v7 Lib->Host slot into a Host->Lib slot
// for forwarding a thrown value or panic in a host reply.
//
// In Format v7, every flat slot tag is identical in both directions EXCEPT
// SlotRefHandle (10, 14 bytes: tag + u64 id + u8 kind + u32 typeID), which
// becomes SlotHandle (9, 9 bytes: tag + u64 id) on Host->Lib.
func forwardSlot(data []byte) ([]byte, error) {
	if len(data) == 0 {
		return nil, fmt.Errorf("empty thrown payload")
	}
	if data[0] == SlotRefHandle {
		if len(data) != 14 {
			return nil, fmt.Errorf("malformed SlotRefHandle payload (%d bytes)", len(data))
		}
		out := make([]byte, 9)
		out[0] = SlotHandle
		copy(out[1:9], data[1:9])
		return out, nil
	}
	r := Reader{B: data}
	r.SkipSlot()
	if err := r.Done(); err != nil {
		return nil, err
	}
	return data, nil
}
