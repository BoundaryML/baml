function main() -> int {
  own arr: int[] = [];
  for (own i = 0; i < 5000; i += 1) { arr.push(5000 - i); };
  for (own i = 0; i < arr.length(); i += 1) {
    for (own j = 0; j < arr.length() - i - 1; j += 1) {
      if arr[j] > arr[j + 1] {
        own tmp = arr[j];
        arr[j] = arr[j + 1];
        arr[j + 1] = tmp;
      };
    };
  };
  return arr[0] + arr[4999];
}
