class Reading {
    sensor: string,
    values: int[],
}

class TooSmall {
    value: int,
}

function total(reading: Reading) -> int throws TooSmall {
    let sum = 0;
    for (let value in reading.values) {
        if (value < 0) {
            throw TooSmall { value: value };
        }
        sum += value;
    }
    sum
}

function describe(reading: Reading) -> string {
    let sum = total(reading) catch (e) {
        TooSmall => {
            return `${reading.sensor}:rejected(${e.value})`;
        },
    };
    `${reading.sensor}:${sum}`
}

function main(name: string = "cross") -> string {
    let left = spawn {
        describe(Reading {
            sensor: "a",
            values: [1, 2, 39],
        })
    };
    let right = spawn {
        describe(Reading {
            sensor: "b",
            values: [5, -7],
        })
    };
    `pure=ok name=${name} ${await left} ${await right} half=${7.0 / 2.0}`
}
