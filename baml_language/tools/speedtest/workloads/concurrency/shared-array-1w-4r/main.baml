function write_n(arr: int[], n: int) -> int {
  own i = 0;
  while i < n { arr.push(i); i += 1; };
  0
}
function read_n(arr: int[], n: int) -> int {
  own i = 0;
  own acc = 0;
  while i < n {
    own len = arr.length();
    if len > 0 { acc = acc + arr[0]; };
    i += 1;
  };
  acc
}
function main() -> int {
  own arr = [0];
  own w = spawn { write_n(arr, 50000) };
  own r1 = spawn { read_n(arr, 12500) };
  own r2 = spawn { read_n(arr, 12500) };
  own r3 = spawn { read_n(arr, 12500) };
  own r4 = spawn { read_n(arr, 12500) };
  (await w) + (await r1) + (await r2) + (await r3) + (await r4);
  arr.length()
}
