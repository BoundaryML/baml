// Library-level codec benchmark (examples/codec_bench.rs): lists, strings, the SDK benches'
// nested profile (sdk_tests type_shapes `ComplexProfile`), a map of classes,
// a wide class. Per shape: echo (both ways), sink (in only), make (out only),
// make_sink (the BAML build alone).

class Address {
  street: string
  zip: int
}

class Person {
  name: string
  age: int
  tags: string[]
  address: Address
  nick: string?
}

class Wide {
  a1: int
  a2: int
  a3: int
  a4: int
  a5: int
  b1: float
  b2: float
  b3: float
  b4: float
  b5: float
  c1: bool
  c2: bool
  c3: bool
  c4: bool
  c5: bool
  d1: string
  d2: string
  d3: string
  d4: string
  d5: string
}

enum AccountTier {
  Free,
  Pro,
  Enterprise,
}

class GeoPoint {
  lat: float
  lng: float
}

class PostalAddress {
  line1: string
  line2: string?
  city: string
  region: string
  postal_code: string
  location: GeoPoint?
}

class ContactMethod {
  label: string
  value: string
  verified: bool
}

class ProfileOwner {
  name: string
  primary_contact: ContactMethod
  backup_contacts: ContactMethod[]
}

class CardPayment {
  brand: string
  last4: string
  billing_address: PostalAddress
}

class WirePayment {
  bank_name: string
  routing_code: string
  reference: string?
}

class LineItem {
  sku: string
  quantity: int
  unit_price: float
  tags: string[]
  attributes: map<string, string>
}

class Invoice {
  id: string
  status: "draft" | "sent" | "paid"
  items: LineItem[]
  payment: CardPayment | WirePayment | null
  notes: string?
}

class AuditEvent {
  actor: string
  action: "created" | "updated" | "approved"
  context: map<string, string>
}

class ComplexProfile {
  id: string
  tier: AccountTier
  owner: ProfileOwner
  addresses: PostalAddress[]
  invoices: Invoice[]
  audit_trail: AuditEvent[]
  metadata: map<string, string>
  featured: Invoice | PostalAddress | string | null
  flags: (int | string | bool)[]
}

function echo_int(x: int) -> int throws never { x }

function echo_ints(xs: int[]) -> int[] throws never { xs }
function sink_ints(xs: int[]) -> int throws never { 0 }
function make_ints(n: int) -> int[] throws never {
  let out: int[] = [];
  let i = 0;
  while (i < n) { out.push(i * 7); i += 1; }
  out
}
function make_sink_ints(n: int) -> int throws never {
  let out: int[] = [];
  let i = 0;
  while (i < n) { out.push(i * 7); i += 1; }
  0
}

function echo_strs(xs: string[]) -> string[] throws never { xs }
function sink_strs(xs: string[]) -> int throws never { 0 }
function make_strs(n: int) -> string[] throws never {
  let out: string[] = [];
  let i = 0;
  while (i < n) { out.push(`item-${i}`); i += 1; }
  out
}
function make_sink_strs(n: int) -> int throws never {
  let out: string[] = [];
  let i = 0;
  while (i < n) { out.push(`item-${i}`); i += 1; }
  0
}

function make_profile() -> ComplexProfile throws never {
  let home = PostalAddress { line1: "1 Compiler Way", line2: null, city: "San Francisco", region: "CA", postal_code: "94107", location: GeoPoint { lat: 37.7749, lng: -122.4194 } };
  let office = PostalAddress { line1: "200 Type Lane", line2: "Suite 42", city: "Oakland", region: "CA", postal_code: "94612", location: null };
  let email = ContactMethod { label: "email", value: "ada@example.com", verified: true };
  let phone = ContactMethod { label: "phone", value: "+1-555-0100", verified: false };
  let invoice = Invoice {
    id: "inv-001",
    status: "sent",
    items: [LineItem { sku: "sdk-pro", quantity: 2, unit_price: 19.5, tags: ["sdk", "typescript"], attributes: { "language": "ts", "support": "priority" } }],
    payment: CardPayment { brand: "visa", last4: "4242", billing_address: home },
    notes: "first invoice",
  };
  let wire = Invoice {
    id: "inv-002",
    status: "paid",
    items: [LineItem { sku: "sdk-enterprise", quantity: 1, unit_price: 250.0, tags: ["sdk", "enterprise"], attributes: { "language": "python", "term": "annual" } }],
    payment: WirePayment { bank_name: "Boundary Bank", routing_code: "110000000", reference: null },
    notes: null,
  };
  ComplexProfile {
    id: "profile-001",
    tier: AccountTier.Enterprise,
    owner: ProfileOwner { name: "Ada Lovelace", primary_contact: email, backup_contacts: [phone] },
    addresses: [home, office],
    invoices: [invoice, wire],
    audit_trail: [
      AuditEvent { actor: "system", action: "created", context: { "source": "fixture" } },
      AuditEvent { actor: "reviewer", action: "approved", context: { "level": "2", "region": "us" } },
    ],
    metadata: { "cohort": "beta", "owner_kind": "internal" },
    featured: invoice,
    flags: [7, "manual-review", true],
  }
}
function echo_profile(p: ComplexProfile) -> ComplexProfile throws never { p }
function sink_profile(p: ComplexProfile) -> int throws never { 0 }
function make_sink_profile() -> int throws never { let p = make_profile(); 0 }

function make_people(n: int) -> map<string, Person> throws never {
  let out: map<string, Person> = {};
  let i = 0;
  while (i < n) {
    out[`person-${i}`] = Person { name: `Ada ${i}`, age: i, tags: ["math", "engines"], address: Address { street: "12 Main St", zip: 12345 }, nick: "Countess" };
    i += 1;
  }
  out
}
function echo_people(m: map<string, Person>) -> map<string, Person> throws never { m }
function sink_people(m: map<string, Person>) -> int throws never { 0 }
function make_sink_people(n: int) -> int throws never { let m = make_people(n); 0 }

function make_wide() -> Wide throws never {
  Wide { a1: 1, a2: 2, a3: 3, a4: 4, a5: 5, b1: 1.5, b2: 2.5, b3: 3.5, b4: 4.5, b5: 5.5, c1: true, c2: false, c3: true, c4: false, c5: true, d1: "one", d2: "two", d3: "three", d4: "four", d5: "five" }
}
function echo_wide(w: Wide) -> Wide throws never { w }
function sink_wide(w: Wide) -> int throws never { 0 }
function make_sink_wide() -> int throws never { let w = make_wide(); 0 }
