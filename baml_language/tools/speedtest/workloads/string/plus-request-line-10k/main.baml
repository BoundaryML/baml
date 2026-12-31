function main() -> int {
  own names = ["apple", "pear", "plum", "fig", "kiwi"];
  own families = ["FR", "VG", "DY"];
  own limit = 25;
  own host = "api.example.com";
  own seed = 7;
  own total = 0;
  for (own i = 0; i < 10000; i += 1) {
    seed = seed * 16807 % 2147483647;
    own org = families[i % 3];
    own item = names[seed % 5];
    own id = seed % 100000;
    own page = i % 50;
    own s = "GET /v1/orgs/" + org + "/items/" + item + "/" + id.to_string() + "?page=" + page.to_string() + "&limit=" + limit.to_string() + "&sort=" + item + "&order=" + org + " host=" + host + " user=" + item + "-" + id.to_string() + " attempt=" + page.to_string() + " region=" + org;
    total += s.length();
  }
  total
}
