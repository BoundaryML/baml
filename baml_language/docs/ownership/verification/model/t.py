import sys
from fuzz import *
T={'laundered look':('''class P2 { mut l: int[] mut r: int[] }
function both(mut xs: int[]) -> P2 loans { mut xs } { borrow p = P2 { l: xs, r: xs }; loan p }''',1),
'lock piece':('own q = Mutex.new(Foo{items:[],name:"a"}); borrow mut c = q.lock().get(0);',1),
'lock piece fn':('function car(m: Handle<Foo>) -> mut Car loans { m } { loan m.lock().items[0] }',1),
'lock piece named':('function car(m: Handle<Foo>) -> mut Car loans { m } { borrow mut g = m.lock(); loan g.items[0] }',0),
'lock whole':('function car(m: Handle<Foo>) -> mut Foo loans { m } { loan m.lock() }',0),
'lock stmt':('own q = Mutex.new(Foo{items:[],name:"a"}); print(q.lock().name);',0),
'once borrow':('borrow g = () -> |own xs| { archive(own xs); print(foo); }; g();',1),
'mut under look':('function same2(mut z: Zip<int,int>) -> mut Zip<int,int> loans { z } { loan z }',1),
'spawn no scope':('spawn { print(foo); };',1),'len first':('xs.push(xs.length());',0),
'replace over loan':('borrow a = foo.items; foo = Foo { items: [], name: "x" };',1),
'wipe view':('function wipe(mut z: Zip<int,int>) -> void { z = Zip { first: [], second: [], curr: 0 }; } borrow mut z = zip(xs, ys); wipe(mut z); print(xs);',0),
'own in clause':('function f(own p: Foo) -> Car[] loans { p.items } { loan p.items }',1)}
for k,(s,w) in T.items():
    e=Checker(s,PP).check(GT); b=bad(s)
    print('ok  ' if bool(e)==bool(w) and (w or not b) else 'FAIL',k,e[:1],b)
