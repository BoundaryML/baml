package bamllib

import (
	"encoding/binary"
	"encoding/json"
	"fmt"
	"math"
	"strconv"
)

// A BAML error a callback received from a nested call and returns is thrown
// on as the callback's own thrown value (or panic). Its bytes came from the
// library and go back to it as a host reply, and the two directions differ:
//
//   - At the top, a union member named with tag 16 is an index into the
//     NESTED function's flat throws union; the library reads a reply's index
//     against the CALLBACK's declared throws union. The member is looked up
//     there by its key and named by its index at the callback's site; where
//     the callback's throws type is not such a union, or lacks the member,
//     the value goes in the plain form (the library takes it, or refuses a
//     value outside the declared type as a contract violation, as it does
//     with the default back end).
//   - Inside a typed form (README "Typed form"), the library writes a union
//     as a bare member index and a function as a bare handle, where a host
//     writes tag 16 (or a self-describing value) and a kind byte plus the
//     handle. Indexes there belong to the member's own declared types, the
//     same at both sites.
//
// retargetThrown rewrites the bytes accordingly.

// forwardHeld is what a BAML error made from library bytes keeps besides
// them: the host values they carry and the declared type they were read
// against (the nested call's throws type; nil for a panic).
type forwardHeld struct {
	values  []heldValue
	handles []*Handle
	throws  *TypeNode
}

// retargetThrown turns a thrown value (or panic) the library wrote under the
// declared type nested into a host reply for a site declaring callback (nil:
// none known, or a panic).
func (p *Program) retargetThrown(data []byte, nested, callback *TypeNode) ([]byte, error) {
	t := retargeter{r: Reader{B: data, prog: p}, p: p, out: make([]byte, 0, len(data)+8)}
	t.sd(nested, callback, 0)
	if err := t.r.Done(); err != nil {
		return nil, err
	}
	return t.out, nil
}

type retargeter struct {
	r   Reader
	p   *Program
	out []byte
}

func (t *retargeter) u8(b byte) { t.out = append(t.out, b) }

func (t *retargeter) u32(x uint32) { t.out = binary.LittleEndian.AppendUint32(t.out, x) }

// copyN copies the next n bytes.
func (t *retargeter) copyN(n int) {
	if len(t.r.B)-t.r.P < n {
		t.r.short()
		return
	}
	t.out = append(t.out, t.r.B[t.r.P:t.r.P+n]...)
	t.r.P += n
}

// copyLen copies a length-prefixed string or byte array.
func (t *retargeter) copyLen() {
	start := t.r.P
	n := t.r.Len()
	if t.r.err != nil {
		return
	}
	t.r.P = start
	t.copyN(4 + n)
}

func (t *retargeter) copyBigint() {
	t.copyN(1)
	t.copyLen()
}

// count reads and copies a count.
func (t *retargeter) count() int {
	n := t.r.Len()
	t.u32(uint32(n))
	return n
}

func stripOptional(n *TypeNode) *TypeNode {
	if n != nil && n.Kind == "optional" {
		return n.Of
	}
	return n
}

// item is the declared type of position k inside n (a list, tuple or map:
// key 0 and value 1 of each entry), or nil.
func item(n *TypeNode, tag byte, k int) *TypeNode {
	n = stripOptional(n)
	if n == nil {
		return nil
	}
	switch {
	case tag == TagList && n.Kind == "list":
		return n.Of
	case (tag == TagTuple || tag == TagTypedTuple) && n.Kind == "tuple" && k < len(n.Items):
		return n.Items[k]
	case tag == TagMap && n.Kind == "map":
		if k == 0 {
			return n.Key
		}
		return n.MapValue()
	}
	return nil
}

func (t *retargeter) enter(depth int) bool {
	if depth >= MaxDepth {
		t.r.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return t.r.err == nil
}

// sd copies a self-describing value whose declared type was nested where
// the library wrote it and is callback where it goes back.
func (t *retargeter) sd(nested, callback *TypeNode, depth int) {
	if !t.enter(depth) {
		return
	}
	tag := t.r.U8()
	if t.r.err != nil {
		return
	}
	if tag == TagMember {
		union := stripOptional(nested)
		i := t.r.U32()
		if t.r.err != nil {
			return
		}
		if union == nil || union.Kind != "union" || int(i) >= len(union.Members) {
			t.r.Failf("union member %d under %s", i, union.String())
			return
		}
		member := union.Members[i]
		if target := stripOptional(callback); target != nil && target.Kind == "union" {
			key := member.canonicalKey(t.p)
			for j, m := range target.Members {
				if m.canonicalKey(t.p) == key {
					t.u8(TagMember)
					t.u32(uint32(j))
					t.typed(member, depth+1)
					return
				}
			}
		}
		t.plain(member, depth+1)
		return
	}
	t.u8(tag)
	switch tag {
	case TagNull:
	case TagBool:
		t.copyN(1)
	case TagInt, TagFloat:
		t.copyN(8)
	case TagString, TagBytes:
		t.copyLen()
	case TagBigint:
		t.copyBigint()
	case TagList, TagTuple, TagMap:
		n := t.count()
		for k := 0; k < n && t.r.err == nil; k++ {
			if tag == TagMap {
				t.sd(item(nested, tag, 0), item(callback, tag, 0), depth+1)
				t.sd(item(nested, tag, 1), item(callback, tag, 1), depth+1)
			} else {
				t.sd(item(nested, tag, k), item(callback, tag, k), depth+1)
			}
		}
	case TagTypedTuple:
		t.copyLen()
		n := t.count()
		for k := 0; k < n && t.r.err == nil; k++ {
			t.sd(item(nested, tag, k), item(callback, tag, k), depth+1)
		}
	case TagInstance:
		id := t.r.U32()
		t.u32(id)
		t.instance(id, nil, depth+1)
	case TagEnum:
		t.copyN(8)
	case TagForeignClass:
		t.copyLen()
		n := t.count()
		for k := 0; k < n && t.r.err == nil; k++ {
			t.copyLen()
			t.sd(nil, nil, depth+1)
		}
	case TagForeignEnum:
		t.copyLen()
		t.copyLen()
	case TagType:
		t.copyLen()
	case TagHandle:
		t.copyN(9)
	case TagHostValue:
		t.copyN(8)
	default:
		t.r.Failf("unknown self-describing tag %d", tag)
	}
}

// instance copies the typed fields of an instance of library type id.
func (t *retargeter) instance(id uint32, args []*TypeNode, depth int) {
	if int(id) >= len(t.p.lib.desc.Types) {
		t.r.Failf("class type id %d out of range", id)
		return
	}
	ty := &t.p.lib.desc.Types[id]
	if ty.Kind == "opaque" {
		t.copyN(8)
		return
	}
	for _, f := range ty.Fields {
		ft := f.Type
		if len(args) > 0 {
			ft = substituteTypeNode(t.p, ft, args)
		}
		t.typed(ft, depth)
	}
}

func classID(t *retargeter, n *TypeNode) (uint32, bool) {
	if n.ID == nil {
		t.r.Failf("class without id")
		return 0, false
	}
	return *n.ID, true
}

// typed copies a value in the typed form of n, as the library writes it,
// into the typed form a host writes.
func (t *retargeter) typed(n *TypeNode, depth int) {
	if !t.enter(depth) {
		return
	}
	if n == nil {
		t.r.Failf("a value of no known type")
		return
	}
	switch n.Kind {
	case "int", "float":
		t.copyN(8)
	case "bool":
		t.copyN(1)
	case "string", "bytes", "type":
		t.copyLen()
	case "bigint":
		t.copyBigint()
	case "null":
	case "literal":
		if n.Bigint {
			t.copyBigint()
		}
	case "class":
		if id, ok := classID(t, n); ok {
			t.instance(id, n.Args, depth+1)
		}
	case "enum":
		t.copyN(4)
	case "optional":
		present := t.r.U8()
		t.u8(present)
		if present == 1 {
			t.typed(n.Of, depth+1)
		}
	case "list":
		count := t.count()
		for k := 0; k < count && t.r.err == nil; k++ {
			t.typed(n.Of, depth+1)
		}
	case "map":
		count := t.count()
		value := n.MapValue()
		for k := 0; k < count && t.r.err == nil; k++ {
			t.typed(n.Key, depth+1)
			t.typed(value, depth+1)
		}
	case "tuple":
		for _, it := range n.Items {
			t.typed(it, depth+1)
		}
	case "union":
		// A bare index from the library; tag 16 and the same index from a
		// host (the member's own declared union, the same at both sites).
		i := t.r.U32()
		if int(i) >= len(n.Members) {
			t.r.Failf("union member %d out of range", i)
			return
		}
		t.u8(TagMember)
		t.u32(i)
		t.typed(n.Members[i], depth+1)
	case "unknown", "interface", "erased":
		t.sd(nil, nil, depth+1)
	case "host_value":
		t.copyN(9)
	case "function":
		// A bare handle from the library; kind 0 (a handle the library
		// issued) and the handle from a host.
		t.u8(0)
		t.copyN(8)
	case "future":
		t.copyN(8)
	default:
		t.r.Failf("values of type %s cannot be thrown on", n.Kind)
	}
}

// plain copies a value in the typed form of n, as the library writes it,
// into the self-describing form.
func (t *retargeter) plain(n *TypeNode, depth int) {
	if !t.enter(depth) {
		return
	}
	if n == nil {
		t.r.Failf("a value of no known type")
		return
	}
	switch n.Kind {
	case "int":
		t.u8(TagInt)
		t.copyN(8)
	case "float":
		t.u8(TagFloat)
		t.copyN(8)
	case "bool":
		t.u8(TagBool)
		t.copyN(1)
	case "string":
		t.u8(TagString)
		t.copyLen()
	case "bytes":
		t.u8(TagBytes)
		t.copyLen()
	case "bigint":
		t.u8(TagBigint)
		t.copyBigint()
	case "type":
		t.u8(TagType)
		t.copyLen()
	case "null":
		t.u8(TagNull)
	case "literal":
		if n.Bigint {
			t.u8(TagBigint)
			t.copyBigint()
			return
		}
		t.literal(n)
	case "class":
		if id, ok := classID(t, n); ok {
			t.u8(TagInstance)
			t.u32(id)
			t.instance(id, n.Args, depth+1)
		}
	case "enum":
		if id, ok := classID(t, n); ok {
			t.u8(TagEnum)
			t.u32(id)
			t.copyN(4)
		}
	case "optional":
		if t.r.U8() == 1 {
			t.plain(n.Of, depth+1)
		} else {
			t.u8(TagNull)
		}
	case "list":
		t.u8(TagList)
		count := t.count()
		for k := 0; k < count && t.r.err == nil; k++ {
			t.plain(n.Of, depth+1)
		}
	case "map":
		t.u8(TagMap)
		count := t.count()
		value := n.MapValue()
		for k := 0; k < count && t.r.err == nil; k++ {
			t.plain(n.Key, depth+1)
			t.plain(value, depth+1)
		}
	case "tuple":
		t.u8(TagTuple)
		t.u32(uint32(len(n.Items)))
		for _, it := range n.Items {
			t.plain(it, depth+1)
		}
	case "union":
		i := t.r.U32()
		if int(i) >= len(n.Members) {
			t.r.Failf("union member %d out of range", i)
			return
		}
		t.plain(n.Members[i], depth+1)
	case "unknown", "interface", "erased":
		t.sd(nil, nil, depth+1)
	case "host_value":
		t.copyN(9)
	case "function", "future":
		t.u8(TagHandle)
		t.copyN(8)
		if n.Kind == "function" {
			t.u8(0)
		} else {
			t.u8(1)
		}
	default:
		t.r.Failf("values of type %s cannot be thrown on", n.Kind)
	}
}

// literal writes a literal type's value (its typed form is empty).
func (t *retargeter) literal(n *TypeNode) {
	var v any
	if err := json.Unmarshal(n.Value, &v); err != nil {
		t.r.Failf("literal %s: %v", n.Value, err)
		return
	}
	switch x := v.(type) {
	case string:
		t.u8(TagString)
		t.u32(uint32(len(x)))
		t.out = append(t.out, x...)
	case bool:
		t.u8(TagBool)
		if x {
			t.u8(1)
		} else {
			t.u8(0)
		}
	case float64:
		if i, err := strconv.ParseInt(string(n.Value), 10, 64); err == nil {
			t.u8(TagInt)
			t.out = binary.LittleEndian.AppendUint64(t.out, uint64(i))
		} else {
			t.u8(TagFloat)
			t.out = binary.LittleEndian.AppendUint64(t.out, math.Float64bits(x))
		}
	default:
		t.r.Failf("literal %s", fmt.Sprint(v))
	}
}
