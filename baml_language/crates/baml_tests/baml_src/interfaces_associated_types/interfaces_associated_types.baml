// Runtime behavior of BEP-057 associated types on interfaces.
//
// Workaround for the test-block local-boxing VM bug: helpers are used
// instead of block-local variables. Type and function names are alpha-renamed
// with per-test prefixes (e.g. `Source` -> `RmfSource`) to avoid namespace
// collisions within the shared compile.

// ─── associated_type_projection_in_throws_position_runs ──────────────────────

class Boom {
    message: string
}

interface Fallible {
    type Error

    function value(self) -> int throws Self.Error

    function value_plus_one(self) -> int throws Self.Error {
        return self.value() + 1
    }
}

class AlwaysFails {
    implements Fallible {
        type Error = Boom

        function value(self) -> int throws Boom {
            throw Boom { message: "boom" }
        }
    }
}

function call_value<F extends Fallible>(value: F) -> int throws F.Error {
    return value.value()
}

function atp_throws_main() -> string {
    own default_result = AlwaysFails {}.value_plus_one() catch (e) {
        Boom => "default:" + e.message
    }
    own generic_result = call_value(AlwaysFails {}) catch (e) {
        Boom => "generic:" + e.message
    }
    // The catch arms make these `int | string` (the int is the
    // non-throwing value); render explicitly — a mixed union is not
    // a valid concat operand.
    return default_result.to_string() + "|" + generic_result.to_string()
}

test "associated_type_projection_in_throws_position_runs" {
    assert.equal(atp_throws_main(), "default:boom|generic:boom")
}

class CaeKaboom {
    data: int
}

interface CaeDriver<Input> {
    type Output
    type Error

    function drive(self, input: Input) -> Self.Output throws Self.Error
}

class CaeTask<T> {
    value: T

    function drive<Output, Error, D extends CaeDriver<CaeTask<T>, Output = Output, Error = Error>>(
        self,
        driver: D,
    ) -> Output throws Error {
        driver.drive(self)
    }
}

class CaeIntDriver {}

implements CaeDriver<CaeTask<int>> for CaeIntDriver {
    type Output = int
    type Error = CaeKaboom

    function drive(self, input: CaeTask<int>) -> int throws CaeKaboom {
        throw CaeKaboom { data: input.value }
    }
}

function cae_main() -> int {
    CaeTask<int> { value: 42 }.drive(CaeIntDriver {}) catch (e) {
        own error: CaeKaboom => error.data
    }
}

test "concrete_associated_error_binds_generic_throws_at_call_site" {
    assert.equal(cae_main(), 42)
}

// ─── default_method_self_call_yielding_associated_type_runs ──────────────────

interface Describable {
    type Output

    function value(self) -> Self.Output throws never

    function describe(self) -> Self.Output throws never {
        return self.value()
    }
}

class Ticket {
    id: string

    implements Describable {
        type Output = string

        function value(self) -> Self.Output {
            return self.id
        }
    }
}

function dms_main() -> string {
    own ticket = Ticket { id: "A-100" }
    return ticket.describe()
}

test "default_method_self_call_yielding_associated_type_runs" {
    assert.equal(dms_main(), "A-100")
}

// ─── blanket_impl_self_associated_projection_uses_bounded_typevar ────────────

interface BspSource {
    type Item
    name: string
    function get(self) -> Self.Item throws never
}

class BspTextSource {
    name: string
    text: string

    implements BspSource {
        type Item = string

        function get(self) -> Self.Item {
            return self.text
        }
    }
}

interface BspRenderable {
    type Output
    function render(self) -> Self.Output throws never
}

class BspWrapped<T extends BspSource<Item = string>> {
    inner: T
}

implements<T extends BspSource<Item = string>> BspRenderable for BspWrapped<T> {
    type Output = T.Item

    function render(self) -> Self.Output {
        return self.inner.get()
    }
}

function bsp_take_source<T extends BspSource<Item = string>>(source: T) -> T.Item {
    return source.get()
}

function bsp_main() -> string {
    own source = BspTextSource { name: "sample", text: "ok" }
    own first = bsp_take_source(source)
    own wrapped = BspWrapped<BspTextSource> { inner: source }

    return first + ":" + wrapped.upcast<BspRenderable<Output = string>>().render()
}

test "blanket_impl_self_associated_projection_uses_bounded_typevar" {
    assert.equal(bsp_main(), "ok:ok")
}

// ─── blanket_impl_concrete_projection_return_resolves_at_callsite ────────────

interface BcpSource {
    type Item
    function get(self) -> Self.Item throws never
}

class BcpTextSource {
    text: string

    implements BcpSource {
        type Item = string

        function get(self) -> Self.Item {
            return self.text
        }
    }
}

interface BcpWrapperView {
    type Output
    function output(self) -> Self.Output throws never
}

class BcpWrapped<S extends BcpSource<Item = string>> {
    inner: S
}

implements<S extends BcpSource<Item = string>> BcpWrapperView for BcpWrapped<S> {
    type Output = S.Item

    function output(self) -> Self.Output {
        return self.inner.get()
    }
}

function bcp_main() -> string {
    own wrapped = BcpWrapped<BcpTextSource> { inner: BcpTextSource { text: "hello" } }
    return wrapped.output()
}

test "blanket_impl_concrete_projection_return_resolves_at_callsite" {
    assert.equal(bcp_main(), "hello")
}

// ─── upcast_of_bounded_typevar_preserves_associated_bindings ─────────────────

interface UpcHasKey {
    type Key
    key: Self.Key
}

interface UpcNamed {
    name: string
}

interface UpcEntity requires UpcHasKey<Key = string>, UpcNamed {
}

class UpcUser {
    id: string
    name: string

    implements UpcHasKey {
        type Key = string
        key as id
    }

    implements UpcNamed {
    }

    implements UpcEntity {
    }
}

class UpcEntityBox<T extends UpcEntity> {
    value: T
}

interface UpcSummarizes {
    type Key
    function key(self) -> Self.Key throws never
    function summary(self) -> string throws never
}

implements<T extends UpcEntity> UpcSummarizes for UpcEntityBox<T> {
    type Key = (T as UpcHasKey).Key

    function key(self) -> Self.Key {
        return self.value.upcast<UpcHasKey<Key = string>>().key
    }

    function summary(self) -> string {
        return self.value.name + ":" + self.key()
    }
}

function upc_entity_key<T extends UpcEntity>(value: T) -> (T as UpcHasKey).Key {
    return value.upcast<UpcHasKey<Key = string>>().key
}

function upc_main() -> string {
    own user = UpcUser { id: "u1", name: "Ada" }
    own key = upc_entity_key(user)
    own boxed = UpcEntityBox<UpcUser> { value: user }
    return boxed.summary() + "|" + key
}

test "upcast_of_bounded_typevar_preserves_associated_bindings" {
    assert.equal(upc_main(), "Ada:u1|u1")
}

// ─── associated_type_default_typevar_satisfies_declared_bound ────────────────

interface AdbSummarizable {
    function summary(self) -> string throws never
}

interface AdbHolder<T extends AdbSummarizable> {
    type Item extends AdbSummarizable = T

    function get(self) -> Self.Item lends { self } throws never
}

class AdbUser {
    name: string

    implements AdbSummarizable {
        function summary(self) -> string {
            return self.name
        }
    }
}

class AdbUserHolder {
    user: AdbUser

    implements AdbHolder<AdbUser> {
        function get(self) -> Self.Item lends { self } {
            lend self.user
        }
    }
}

function adb_summarize<H extends AdbHolder<AdbUser>>(holder: H) -> string {
    return holder.get().summary()
}

function adb_main() -> string {
    return adb_summarize(AdbUserHolder { user: AdbUser { name: "Ada" } })
}

test "associated_type_default_typevar_satisfies_declared_bound" {
    assert.equal(adb_main(), "Ada")
}

// ─── abstract_associated_projection_bound_method_dispatch_runs ───────────────

interface ApdSomeInterface {
    function label(self) -> string throws never

    function same_label(self, other: Self) -> bool throws never {
        return self.label() == other.label()
    }
}

interface ApdHolder {
    type Item extends ApdSomeInterface

    function get(self) -> Self.Item lends { self } throws never
}

class ApdWidget {
    name: string

    implements ApdSomeInterface {
        function label(self) -> string {
            return self.name
        }
    }
}

class ApdWidgetHolder {
    item: ApdWidget

    implements ApdHolder {
        type Item = ApdWidget

        function get(self) -> ApdWidget lends { self } {
            lend self.item
        }
    }
}

function apd_label_from_holder<H extends ApdHolder>(holder: H) -> string {
    borrow item = holder.get()
    return item.label()
}

function apd_holder_matches_itself<H extends ApdHolder>(holder: H) -> bool {
    borrow item = holder.get()
    return item.same_label(item)
}

function apd_main() -> string {
    own holder = ApdWidgetHolder { item: ApdWidget { name: "alpha" } }
    own same = if apd_holder_matches_itself(holder) { "true" } else { "false" }
    return apd_label_from_holder(holder) + ":" + same
}

test "abstract_associated_projection_bound_method_dispatch_runs" {
    assert.equal(apd_main(), "alpha:true")
}

// ─── inferred_native_generic_type_arg_from_interface_associated_return_runs ──

interface IngIterator {
    type Item

    function next(self) -> Self.Item throws never
}

class IngIntIterator {
    value: int

    implements IngIterator {
        type Item = int?

        function next(self) -> Self.Item {
            return self.value
        }
    }
}

function ing_stringify_next(iter: IngIterator<Item = int?>) -> string {
    return baml.json.stringify(iter.next())
}

function ing_main() -> string {
    return ing_stringify_next(IngIntIterator { value: 7 })
}

test "inferred_native_generic_type_arg_from_interface_associated_return_runs" {
    assert.equal(ing_main(), "7")
}

// ─── runtime_dispatch_substitutes_class_typevar_in_associated_type_binding ───

interface RdsContainer {
    type Item

    function get(self) -> Self.Item lends { self } throws never
}

class RdsBox<T> {
    value: T

    implements RdsContainer {
        type Item = T

        function get(self) -> T lends { self } {
            lend self.value
        }
    }
}

function rds_unwrap(c: RdsContainer<Item = int>) -> int {
    return c.get()
}

function rds_main() -> int {
    return rds_unwrap(RdsBox<int> { value: 42 })
}

test "runtime_dispatch_substitutes_class_typevar_in_associated_type_binding" {
    assert.equal(rds_main(), 42)
}

// ─── runtime_dispatch_substitutes_class_typevar_inside_nested_associated_binding ─

interface RdnSource {
    type Item

    function get(self) -> Self.Item lends { self } throws never
}

interface RdnOuter {
    type Inner

    function inner(self) -> Self.Inner lends { self } throws never
}

class RdnBox<T> {
    value: T

    implements RdnSource {
        type Item = T

        function get(self) -> T lends { self } {
            lend self.value
        }
    }
}

class RdnOuterBox<T> {
    source: RdnSource<Item = T>

    implements RdnOuter {
        type Inner = RdnSource<Item = T>

        function inner(self) -> RdnSource<Item = T> lends { self } {
            lend self.source
        }
    }
}

function rdn_unwrap(outer: RdnOuter<Inner = RdnSource<Item = int>>) -> int {
    return outer.inner().get()
}

function rdn_main() -> int {
    return rdn_unwrap(RdnOuterBox<int> { source: RdnBox<int> { value: 42 } })
}

test "runtime_dispatch_substitutes_class_typevar_inside_nested_associated_binding" {
    assert.equal(rdn_main(), 42)
}

// ─── runtime_match_filters_by_associated_type_binding ────────────────────────

interface RmfSource {
    type Item

    function get(self) -> Self.Item throws never
}

class RmfIntSource {
    value: int

    implements RmfSource {
        type Item = int

        function get(self) -> int {
            return self.value
        }
    }
}

class RmfStringSource {
    value: string

    implements RmfSource {
        type Item = string

        function get(self) -> string {
            return self.value
        }
    }
}

function rmf_score(source: RmfSource<Item = int> | RmfSource<Item = string>) -> int {
    return match (source) {
        borrow ints: RmfSource<Item = int> => ints.get(),
        _ => 0,
    }
}

function rmf_main() -> int {
    return rmf_score(RmfStringSource { value: "no" }) + rmf_score(RmfIntSource { value: 7 })
}

test "runtime_match_filters_by_associated_type_binding" {
    assert.equal(rmf_main(), 7)
}

// ─── runtime_destructure_filters_by_associated_type_binding ──────────────────

interface RdfSource {
    type Item

    value: Self.Item
}

class RdfIntSource {
    value: int

    implements RdfSource {
        type Item = int
    }
}

class RdfStringSource {
    value: string

    implements RdfSource {
        type Item = string
    }
}

function rdf_score(source: RdfSource<Item = int> | RdfSource<Item = string>) -> int {
    return match (source) {
        RdfSource<Item = int> { value } => value,
        _ => 0,
    }
}

function rdf_main() -> int {
    return rdf_score(RdfStringSource { value: "no" }) + rdf_score(RdfIntSource { value: 9 })
}

test "runtime_destructure_filters_by_associated_type_binding" {
    assert.equal(rdf_main(), 9)
}

// ─── reflection_implements_respects_associated_type_bindings ─────────────────

interface RfiSource {
    type Item
}

class RfiIntSource {
    implements RfiSource {
        type Item = int
    }
}

class RfiStringSource {
    implements RfiSource {
        type Item = string
    }
}

function rfi_main() -> int {
    own score = 0
    if RfiIntSource.type().implements(reflect.Type.of<RfiSource<Item = int>>()) {
        score = score + 1
    }
    if RfiIntSource.type().implements(reflect.Type.of<RfiSource<Item = string>>()) {
        score = score + 10
    }
    if RfiStringSource.type().implements(reflect.Type.of<RfiSource<Item = string>>()) {
        score = score + 100
    }
    if RfiStringSource.type().implements(reflect.Type.of<RfiSource<Item = int>>()) {
        score = score + 1000
    }
    return score
}

test "reflection_implements_respects_associated_type_bindings" {
    assert.equal(rfi_main(), 101)
}

// ─── reflection_resolves_generic_class_associated_type_binding ───────────────
//
// A generic class's `type Item = T` binding resolves precisely at the
// instantiation: `RfgBox<int>` *is* `RfgSource<Item = int>` (consistent with
// runtime dispatch and with how Rust resolves the projection), but it is
// *not* `RfgSource<Item = string>`.

interface RfgSource {
    type Item
}

class RfgBox<T> {
    value: T

    implements RfgSource {
        type Item = T
    }
}

function rfg_main() -> int {
    own box_int = RfgBox<int>.type()
    own int_source = reflect.Type.of<RfgSource<Item = int>>()
    own string_source = reflect.Type.of<RfgSource<Item = string>>()

    own score = 0
    if box_int.implements(int_source) {
        score = score + 1
    }
    if box_int.implements(string_source) {
        score = score + 10
    }
    if string_source.implemented_by(box_int) {
        score = score + 100
    }
    return score
}

// `RfgBox<int>.implements(RfgSource<Item = int>)` holds (+1); the two
// `Item = string` membership checks are correctly false.
test "reflection_resolves_generic_class_associated_type_binding" {
    assert.equal(rfg_main(), 1)
}

// ─── reflection_respects_generic_interface_impl_bound ────────────────────────
//
// An impl-level bound that is itself a generic interface carrying an
// associated binding (`T extends RgbSource<Item = int>`). The runtime
// resolver must discharge it as a nested obligation *at that exact
// instantiation*: a type implementing `RgbSource<Item = int>` satisfies the
// blanket impl, while one implementing `RgbSource<Item = string>` does not.

interface RgbSource {
    type Item
}

class RgbIntSource {
    implements RgbSource {
        type Item = int
    }
}

class RgbStrSource {
    implements RgbSource {
        type Item = string
    }
}

interface RgbIntSourced {}
implement<T extends RgbSource<Item = int>> RgbIntSourced for T {}

function rgb_main() -> int {
    own score = 0
    if RgbIntSource.type().implements(reflect.Type.of<RgbIntSourced>()) {
        score = score + 1
    }
    if RgbStrSource.type().implements(reflect.Type.of<RgbIntSourced>()) {
        score = score + 10
    }
    return score
}

test "reflection_respects_generic_interface_impl_bound" {
    assert.equal(rgb_main(), 1)
}

// ─── reflection_respects_generic_interface_impl_bound_plain_args ─────────────
//
// The plain-args form of a generic-interface bound (`T extends
// RpaContainer<int>`, an interface *type argument* rather than an associated
// binding). The resolver substitutes the bound's args and requires the
// type-arg to implement the interface at exactly that instantiation.

interface RpaContainer<T> {}
class RpaIntBox {
    implements RpaContainer<int> {}
}
class RpaStrBox {
    implements RpaContainer<string> {}
}

interface RpaNeedsIntContainer {}
implement<T extends RpaContainer<int>> RpaNeedsIntContainer for T {}

function rpa_main() -> int {
    own score = 0
    if RpaIntBox.type().implements(reflect.Type.of<RpaNeedsIntContainer>()) {
        score = score + 1
    }
    if RpaStrBox.type().implements(reflect.Type.of<RpaNeedsIntContainer>()) {
        score = score + 10
    }
    return score
}

test "reflection_respects_generic_interface_impl_bound_plain_args" {
    assert.equal(rpa_main(), 1)
}

// ─── reflection_literal_type_uses_concrete_base_impls ────────────────────────
//
// A literal type uses its concrete type's impls: `1` is an `int`, so
// reflection normalizes it to its concrete base before consulting the
// registry. It must answer exactly as `type_of<int>()` does.

interface RltDebuggable {
    function debug(self) -> string throws never
}
implements RltDebuggable for int {
    function debug(self) -> string { return "int" }
}

function rlt_main() -> int {
    own score = 0
    if reflect.Type.of<1>().implements(reflect.Type.of<RltDebuggable>()) {
        score = score + 1
    }
    if int.type().implements(reflect.Type.of<RltDebuggable>()) {
        score = score + 10
    }
    return score
}

test "reflection_literal_type_uses_concrete_base_impls" {
    assert.equal(rlt_main(), 11)
}

// ─── reflection_enum_variant_type_uses_concrete_base_impls ───────────────────
//
// `RevColor.Red` as a type uses `RevColor`'s impls — reflection normalizes
// the enum-variant type to its enum base before consulting the registry.

interface RevNamed {
    function name(self) -> string throws never
}
enum RevColor { Red  Green }
implements RevNamed for RevColor {
    function name(self) -> string { return "color" }
}

function rev_main() -> int {
    own score = 0
    if reflect.Type.of<RevColor.Red>().implements(reflect.Type.of<RevNamed>()) {
        score = score + 1
    }
    if RevColor.type().implements(reflect.Type.of<RevNamed>()) {
        score = score + 10
    }
    return score
}

test "reflection_enum_variant_type_uses_concrete_base_impls" {
    assert.equal(rev_main(), 11)
}

// ─── self-referential associated bound ─────────────────────────────────────
// `type Peer extends SrabNode` on `SrabNode` itself is a valid bound (a
// constraint head never demands the target's associated types be pinned).
// Regression: this used to reach emit as an unreported Error sentinel and
// panic the interface-registry build.

interface SrabNode {
    type Peer extends SrabNode
    function srab_tag(self) -> string throws never
}

class SrabLeaf {
    label: string
    implements SrabNode {
        type Peer = SrabLeaf;
        function srab_tag(self) -> string throws never { return self.label }
    }
}

function srab_main() -> string {
    own leaf = SrabLeaf { label: "leaf" };
    return leaf.srab_tag()
}

test "self_referential_associated_bound_compiles_and_runs" {
    assert.equal(srab_main(), "leaf")
}

// ── Own-generic bounds keyed past associated types ───────────────────────────
// An interface method's frame is [Self, iface params..] — associated types
// are NOT slots — so a bound on an own generic declared AFTER an associated
// type must key to that own generic. Regression: a shifted bounds cursor
// keyed `X`'s bound onto `Y` (dropping the tail), so the default body lost
// the bound its own signature declared and `a.tag_of()` failed to resolve.

interface OgbTagged {
    function tag_of(self) -> string throws never
}

interface OgbTallier {
    type Marker
    function tally<X extends OgbTagged, Y>(self, a: X, extra: Y) -> string throws never {
        return a.tag_of()
    }
}

class OgbCard {
    implements OgbTagged {
        function tag_of(self) -> string throws never { return "card" }
    }
}

class OgbSums {
    implements OgbTallier {
        type Marker = int;
    }
}

function ogb_main(s: OgbSums, c: OgbCard) -> string {
    return s.tally(c, 1)
}

test "own_generic_bound_after_associated_type_reaches_default_body" {
    assert.equal(ogb_main(OgbSums {}, OgbCard {}), "card")
}

// ── Foreign-instantiation projections keep their own realization ─────────────
// A class may implement one interface at several instantiations. Inside one
// realization's implements block, a written `(FipBoth as I<other>).X` names
// the OTHER instantiation's member and must resolve to THAT realization's
// pin — the projection's base is the block's own receiver, so only the
// qualifier's generics tell the two realizations apart. (Today the ground
// projection reduces eagerly at lowering; the sibling-pin collapse also
// compares the qualifier's generics, so the pin holds even for a lane that
// defers the reduction.)

interface FipConv<T> {
    type Wide
    type Out
}

// The two instantiations' `Out` pins DIFFER on purpose: were they equal, a
// lane that wrongly resolved the outer qualifier against the `int`
// instantiation would still type-check, and the pin below would be vacuous.
class FipBoth {
    implements FipConv<int> {
        type Wide = string;
        type Out = int;
    }
    implements FipConv<float> {
        type Wide = bool;
        type Out = (FipBoth as FipConv<int>).Wide;
    }
}

function fip_probe(x: (FipBoth as FipConv<float>).Out) -> string throws never {
    return x
}

test "foreign_instantiation_projection_keeps_its_own_realization" {
    assert.equal(fip_probe("ok"), "ok")
}

// ── `Self.X` stays a projection under a name-colliding own generic ───────────
// Associated types are not frame slots, so `Self.Item` in a default body must
// lower as a projection over `Self` and reduce through the receiver's rule —
// even when an OWN generic shares the associated type's name. Regression: a
// slot-by-name shortcut in MIR template lowering matched the innermost frame
// slot named `Item`, silently substituting the own generic (int at the call
// below) for the projection (string), which flipped the `if let` arm.

interface NcpBox {
    type Item
    function classify<Item>(self, val: unknown, tag: Item) -> string throws never {
        if borrow v: Self.Item = val {
            return "assoc"
        } else {
            return "other"
        }
    }
}

class NcpHolder {
    implements NcpBox {
        type Item = string;
    }
}

function ncp_probe(h: NcpHolder) -> string throws never {
    return h.classify("s", 1) + "|" + h.classify(2, 3)
}

test "self_projection_survives_name_colliding_own_generic" {
    assert.equal(ncp_probe(NcpHolder {}), "assoc|other")
}

// A union whose arms bind an associated type differently still dispatches.
// Associated types are outputs of the impl each arm selects, so they take no
// part in finding the interface the arms share. Regression (#5626): MIR
// derived the shared interface again, keyed on each arm's realized view,
// found none when `Out` differed, and emitted a direct call to the bodyless
// interface method.

interface UadNamed {
    type Out;
    function name(self) -> string throws never;
}

class UadText {
    implements UadNamed {
        type Out = string;
        function name(self) -> string {
            "text"
        }
    }
}

class UadCount {
    implements UadNamed {
        type Out = int;
        function name(self) -> string {
            "count"
        }
    }
}

class UadHolder {
    item: UadText | UadCount,
}

function uad_pick(count: bool) -> UadText | UadCount throws never {
    if (count) {
        UadCount {}
    } else {
        UadText {}
    }
}

test "union_arms_with_different_associated_types_dispatch" {
    own x = uad_pick(true);
    assert.equal(x.name(), "count");
    assert.equal(uad_pick(false).name(), "text");
    own holder = UadHolder { item: UadCount {} };
    assert.equal(holder.item.name(), "count");
    borrow bound = x.name;
    assert.equal(bound(), "count")
}

// A union member is typed per arm. `Self.Out` is whatever the arm holding the
// value binds, so a method's return is the union of what the arms return, and
// a parameter needs one type every arm agrees on. Regression (#5627): the
// call was typed with the opaque `(A | B as I).Out`, one type for every value
// of the union, so no result was usable and one arm's `Out` passed as
// another's.

interface UpaSlot {
    type Out;
    function get(self) -> Self.Out throws never;
    function show(self, p: Self.Out) -> string throws never;
}

class UpaText {
    implements UpaSlot {
        type Out = string;
        function get(self) -> string {
            "text"
        }
        function show(self, p: string) -> string {
            `text:${p}`
        }
    }
}

class UpaCount {
    implements UpaSlot {
        type Out = int;
        function get(self) -> int {
            7
        }
        function show(self, p: int) -> string {
            `count:${p}`
        }
    }
}

class UpaLabel {
    implements UpaSlot {
        type Out = string;
        function get(self) -> string {
            "label"
        }
        function show(self, p: string) -> string {
            `label:${p}`
        }
    }
}

function upa_get(x: UpaText | UpaCount) -> string | int throws never {
    x.get()
}

function upa_show(x: UpaText | UpaLabel, y: UpaText | UpaLabel) -> string throws never {
    x.show(y.get())
}

test "union_member_is_typed_per_arm" {
    assert.equal(upa_get(UpaText {}), "text");
    assert.equal(upa_get(UpaCount {}), 7);
    assert.equal(upa_show(UpaText {}, UpaLabel {}), "text:label");
    assert.equal(upa_show(UpaLabel {}, UpaText {}), "label:text")
}

// Per-arm typing holds where the signature is finished at the call site (a
// method with its own generics), for a bound method value, and when the arms
// agree only by equivalence (an alias of `string` and `string`).

type UgaStr = string;

interface UgaSlot {
    type Out;
    function get(self) -> Self.Out throws never;
    function show(self, p: Self.Out) -> string throws never;
    function wrap<T>(self, t: T) -> Self.Out throws never {
        self.get()
    }
}

class UgaText {
    implements UgaSlot {
        type Out = string;
        function get(self) -> string {
            "text"
        }
        function show(self, p: string) -> string {
            `text:${p}`
        }
    }
}

class UgaLabel {
    implements UgaSlot {
        type Out = UgaStr;
        function get(self) -> UgaStr {
            "label"
        }
        function show(self, p: UgaStr) -> string {
            `label:${p}`
        }
    }
}

class UgaCount {
    implements UgaSlot {
        type Out = int;
        function get(self) -> int {
            7
        }
        function show(self, p: int) -> string {
            `count:${p}`
        }
    }
}

function uga_text_or_label(label: bool) -> UgaText | UgaLabel throws never {
    if (label) {
        UgaLabel {}
    } else {
        UgaText {}
    }
}

function uga_text_or_count(count: bool) -> UgaText | UgaCount throws never {
    if (count) {
        UgaCount {}
    } else {
        UgaText {}
    }
}

test "union_member_per_arm_generic_method_value_and_alias" {
    own x = uga_text_or_label(true);
    assert.equal(x.show("s"), "label:s");
    assert.equal(x.wrap<int>(2), "label");
    own y = uga_text_or_count(true);
    own wrapped: string | int = y.wrap(true);
    assert.equal(wrapped, 7);
    borrow get = y.get;
    assert.equal(get(), 7)
}

interface XpBin<K> {
    function get(self, key: K) -> int throws never;
}

interface XpStore {
    type Key;
    type Item extends XpBin<Self.Key>;
    function item(self) -> Self.Item throws never;
    function key(self) -> Self.Key throws never;
}

class XpNamed {
    values: map<string, int>,

    implements baml.Clone {}

    implements XpBin<string> {
        function get(self, key: string) -> int throws never {
            self.values[key] ?? 0
        }
    }

    implements XpStore {
        type Key = string;
        type Item = XpNamed;
        function item(self) -> XpNamed throws never {
            self.clone()
        }
        function key(self) -> string throws never {
            "a"
        }
    }
}

function xp_get<K, B extends XpBin<K>>(bin: B, key: K) -> int throws never {
    bin.get(key)
}

class XpPicked<K, B extends XpBin<K>> {
    bin: B,
    key: K,
}

function xp_picked<S extends XpStore>(store: S) -> XpPicked<S.Key, S.Item> throws never {
    XpPicked {
        bin: store.item(),
        key: store.key(),
    }
}

function xp_first<S extends XpStore>(store: S) -> int throws never {
    xp_get(store.item(), store.key())
}

test "an associated type's bound names another associated type of its owner" {
    own store = XpNamed { values: { "a": 7 } };
    assert.equal(xp_first(store), 7);
    assert.equal(xp_picked(store).bin.get("a"), 7)
}
