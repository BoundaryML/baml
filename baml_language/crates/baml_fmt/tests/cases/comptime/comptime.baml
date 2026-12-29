function to_map<T>(x: T) -> map<string, string> {
    let out: map<string, string> = {};
    comptime   for(let f in reflect.fields<T>()){
      out[f.name]=reflect.field(x,f).to_string();
    }
    // Only for lists.
    comptime let  fields=reflect.fields<T>()  ;
    comptime if(fields.length()==0){ comptime_error("empty") } else if let a: int = one() { g(a) } else { g(2) }
    let names = comptime{ fields.map((f)->{f.name}) };
    reflect.field( x , fields[0] )+=1;
    call(comptime { let a = 1; a + 1 }, comptime { a_long_name_of_a_function(with_a_long_argument, and_another_one) });
    out
}
let columns=comptime { 1 }
