package baml_go

import (
	"errors"
	"fmt"
	"runtime"
	"slices"

	"github.com/boundaryml/baml-go/internal/cffi"
	"google.golang.org/protobuf/proto"
)

type typePosition uint8

const (
	typeAnnotation typePosition = iota + 1
	typeHeld
	typeStated
)

type headed interface {
	GetName() string
	GetLive() uint64
	GetAnonymousLabel() string
}

func nominalNode(value *cffi.BamlTy) (kind string, node headed, ok bool) {
	switch item := value.GetTy().(type) {
	case *cffi.BamlTy_ClassTy:
		return "class", item.ClassTy, item.ClassTy != nil
	case *cffi.BamlTy_Enum:
		return "enum", item.Enum, item.Enum != nil
	case *cffi.BamlTy_TypeAlias:
		return "type alias", item.TypeAlias, item.TypeAlias != nil
	case *cffi.BamlTy_Interface:
		return "interface", item.Interface, item.Interface != nil
	case *cffi.BamlTy_EnumVariant:
		return "enum variant", item.EnumVariant, item.EnumVariant != nil
	default:
		return "", nil, false
	}
}

func validateHead(kind string, node headed, position typePosition) error {
	switch {
	case node.GetLive() != 0:
		if position == typeAnnotation {
			return fmt.Errorf("%s annotation carries a runtime declaration reference", kind)
		}
	case node.GetName() != "":
	case node.GetAnonymousLabel() != "":
		if position == typeStated {
			return fmt.Errorf("%s %q is an anonymous declaration, which cannot be stated", kind, node.GetAnonymousLabel())
		}
	default:
		return fmt.Errorf("%s descriptor names no declaration", kind)
	}
	return nil
}

func setLiveHead(value *cffi.BamlTy, key uint64) {
	switch item := value.GetTy().(type) {
	case *cffi.BamlTy_ClassTy:
		item.ClassTy.Head = &cffi.BamlTyClass_Live{Live: key}
	case *cffi.BamlTy_Enum:
		item.Enum.Head = &cffi.BamlTyEnum_Live{Live: key}
	case *cffi.BamlTy_TypeAlias:
		item.TypeAlias.Head = &cffi.BamlTyTypeAlias_Live{Live: key}
	case *cffi.BamlTy_Interface:
		item.Interface.Head = &cffi.BamlTyInterface_Live{Live: key}
	case *cffi.BamlTy_EnumVariant:
		item.EnumVariant.Head = &cffi.BamlTyEnumVariant_Live{Live: key}
	default:
		panic(fmt.Sprintf("baml_go: %T has no head to point at a live row", value.GetTy()))
	}
}

func bamlTypeChildren(value *cffi.BamlTy) []*cffi.BamlTy {
	switch item := value.GetTy().(type) {
	case *cffi.BamlTy_ClassTy:
		return item.ClassTy.GetTypeArgs()
	case *cffi.BamlTy_TypeAlias:
		return item.TypeAlias.GetTypeArgs()
	case *cffi.BamlTy_Interface:
		children := slices.Clone(item.Interface.GetTypeArgs())
		for _, binding := range item.Interface.GetBindings() {
			children = append(children, binding.GetTy())
		}
		return children
	case *cffi.BamlTy_List:
		return []*cffi.BamlTy{item.List.GetItem()}
	case *cffi.BamlTy_Map:
		return []*cffi.BamlTy{item.Map.GetKey(), item.Map.GetValue()}
	case *cffi.BamlTy_Optional:
		return []*cffi.BamlTy{item.Optional.GetInner()}
	case *cffi.BamlTy_Union:
		return item.Union.GetOptions()
	case *cffi.BamlTy_Tuple:
		return item.Tuple.GetItems()
	case *cffi.BamlTy_Function:
		children := make([]*cffi.BamlTy, 0, len(item.Function.GetParams())+2)
		for _, param := range item.Function.GetParams() {
			children = append(children, param.GetTy())
		}
		return append(children, item.Function.GetRet(), item.Function.GetThrows())
	case *cffi.BamlTy_Future:
		return []*cffi.BamlTy{item.Future.GetValue(), item.Future.GetError()}
	case *cffi.BamlTy_AssociatedTypeProjection:
		return []*cffi.BamlTy{item.AssociatedTypeProjection.GetBase(), item.AssociatedTypeProjection.GetInterface()}
	default:
		return nil
	}
}

func visitLiveHeads(value *cffi.BamlTy, visit func(node *cffi.BamlTy, key uint64) error) error {
	stack := []*cffi.BamlTy{value}
	for len(stack) > 0 {
		last := len(stack) - 1
		node := stack[last]
		stack = stack[:last]
		if node == nil {
			continue
		}
		if _, head, ok := nominalNode(node); ok && head.GetLive() != 0 {
			if err := visit(node, head.GetLive()); err != nil {
				return err
			}
		}
		stack = append(stack, bamlTypeChildren(node)...)
	}
	return nil
}

func liveHeadKeys(value *cffi.BamlTy) []uint64 {
	var keys []uint64
	_ = visitLiveHeads(value, func(_ *cffi.BamlTy, key uint64) error {
		keys = append(keys, key)
		return nil
	})
	return keys
}

func repointLiveHeads(value *cffi.BamlTy, replace func(uint64) (uint64, error)) (*cffi.BamlTy, error) {
	copied := proto.Clone(value).(*cffi.BamlTy)
	err := visitLiveHeads(copied, func(node *cffi.BamlTy, key uint64) error {
		replacement, err := replace(key)
		if err != nil {
			return err
		}
		setLiveHead(node, replacement)
		return nil
	})
	return copied, err
}

type liveTypeRows struct {
	keys []uint64
	parts []*liveTypeRows
}

var (
	cloneOutboundTypeRow = nativeHandleClone
	releaseTypeRow       = nativeHandleRelease
)

func finalizeLiveTypeRows(rows *liveTypeRows) {
	for _, key := range rows.keys {
		releaseTypeRow(key)
	}
	rows.keys = nil
}

func composeBAMLType(value *cffi.BamlTy, parts ...BAMLType) BAMLType {
	var owners []*liveTypeRows
	for _, part := range parts {
		if part.err != nil {
			return BAMLType{err: part.err}
		}
		if part.rows != nil && !slices.Contains(owners, part.rows) {
			owners = append(owners, part.rows)
		}
	}
	switch len(owners) {
	case 0:
		return BAMLType{value: value}
	case 1:
		return BAMLType{value: value, rows: owners[0]}
	default:
		return BAMLType{value: value, rows: &liveTypeRows{parts: owners}}
	}
}

func adoptReturnedType(returned *cffi.BamlTy) (BAMLType, error) {
	rows := &liveTypeRows{}
	adopted, err := repointLiveHeads(returned, func(key uint64) (uint64, error) {
		cloned, err := cloneOutboundTypeRow(key)
		if err != nil {
			return 0, fmt.Errorf("clone runtime declaration reference: %w", err)
		}
		if cloned == 0 {
			return 0, errors.New("clone runtime declaration reference: runtime returned a zero handle")
		}
		rows.keys = append(rows.keys, cloned)
		return cloned, nil
	})
	if err != nil {
		finalizeLiveTypeRows(rows)
		return BAMLType{}, err
	}
	if len(rows.keys) == 0 {
		return BAMLType{value: adopted}, nil
	}
	runtime.SetFinalizer(rows, finalizeLiveTypeRows)
	return BAMLType{value: adopted, rows: rows}, nil
}

func (value BAMLType) transfers() bool {
	return value.err == nil && len(liveHeadKeys(value.value)) != 0
}

func (value BAMLType) stated(transaction *inputTransaction) (*cffi.BamlTy, error) {
	if err := validateBAMLTypeValue(value, typeStated); err != nil {
		return nil, err
	}
	if !value.transfers() {
		return value.value, nil
	}
	if value.rows == nil {
		return nil, errors.New("type names a runtime declaration without holding a reference to it")
	}
	if transaction == nil {
		return nil, errors.New("a type naming a runtime declaration is sent only within a call's input transaction")
	}
	stated, err := repointLiveHeads(value.value, func(key uint64) (uint64, error) {
		return cloneForInput(transaction, key, "runtime declaration")
	})
	runtime.KeepAlive(value.rows)
	if err != nil {
		return nil, err
	}
	return stated, nil
}

func typesTransfer(types []BAMLType) bool {
	return slices.ContainsFunc(types, BAMLType.transfers)
}
