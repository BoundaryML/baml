function f(v: int | string, d: string) -> string {
    own r = match (v) {
        own s: string => s,
              //         ^ string
        own n: int => d,
    };
    r
 // ^ string
}
