// 200 concurrent GETs to $REPRO_URL; prints how many failed and the first
// error message. Exits 0 either way.
function fetch_one(url: string) -> string {
    let r = {
        let resp = baml.http.fetch(url);
        "ok " + resp.status_code.to_string() + " " + resp.text()
    } catch (e) {
        _ => "error",
    };
    r
}

function main_test() -> int {
    let url = baml.env.get_or_panic("REPRO_URL");
    let rounds = 20;
    let failed = 0;
    let k = 0;
    while (k < rounds) {
        let fs: baml.future.Future<string, never>[] = [];
        let i = 0;
        while (i < 200) {
            fs.push(spawn { fetch_one(url) });
            i += 1;
        }
        let j = 0;
        while (j < 200) {
            let r = await fs[j];
            if (r != "ok 200 hello") {
                failed += 1;
            }
            j += 1;
        }
        k += 1;
    }
    baml.io.println("failed " + failed.to_string() + " of " + (rounds * 200).to_string());
    0
}
