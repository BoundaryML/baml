// Time to safepoint: one task runs a long arithmetic loop that allocates
// nothing, while four others allocate short-lived arrays and so request
// collections. Every collection has to wait until the looping task reaches a
// safepoint (a loop back-edge poll on native, the VM's periodic check).
function spin(n: int) -> int {
  let s = 1;
  let i = 0;
  while (i < n) {
    s = (s * 31 + i) % 1000003;
    i += 1;
  }
  s
}

function churn(seed: int) -> int {
  let sum = 0;
  let i = 0;
  while (i < 60000) {
    let a = [i, seed, i + seed, i * 2];
    sum = (sum + a[2] + a.length()) % 1000003;
    i += 1;
  }
  sum
}

function main() -> int {
  let looper = spawn { spin(30000000) };
  let a = spawn { churn(1) };
  let b = spawn { churn(2) };
  let c = spawn { churn(3) };
  let d = spawn { churn(4) };
  ((await looper) + (await a) + (await b) + (await c) + (await d)) % 1000003
}
