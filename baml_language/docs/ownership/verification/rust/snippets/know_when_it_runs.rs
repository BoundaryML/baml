include!("../prelude.rs");
// doc: 20a4b11c class Ticket {
// `defer` is a guard's Drop. Rust also ends names newest first, and the old value on assignment.
struct Ticket { id: i32 }
impl Drop for Ticket { fn drop(&mut self) { print(&self.id); } }
struct Defer;
impl Drop for Defer { fn drop(&mut self) { print("almost done"); } }
fn f() {
    let first = Ticket { id: 1 };
    let _d = Defer;
    let mut second = Ticket { id: 2 };
    second = Ticket { id: 3 };
    print("working");
}
