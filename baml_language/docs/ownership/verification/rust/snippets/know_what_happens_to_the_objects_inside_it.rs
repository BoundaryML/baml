include!("../prelude.rs");
// doc: 3249c95b class Ticket {
struct Ticket { id: i64 }
impl Drop for Ticket { fn drop(&mut self) { println!("closed {}", self.id); } }
struct Trip { there: Ticket, back: Ticket }
impl Drop for Trip { fn drop(&mut self) { println!("trip over {}", self.there.id); } }
fn main() {
    let trip = Trip { back: Ticket { id: 2 }, there: Ticket { id: 1 } };
    drop(trip); // trip over 1, closed 1, closed 2
}
