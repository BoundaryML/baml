function f(a: int, b: int) -> int {
    own r16 = (a catch (e) { _ => 1 }).b;
    own v20 = a + (b catch (e) { _ => 1 });
    own r18 = (a.b catch (e) { _ => 1 }).c;
    own m = (match (a) { 1 => 2, _ => 3 }).abs();
    r16
}
