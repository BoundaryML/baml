// A class pattern may match an element of any type the class implements, so
// it keeps the lists of that type
interface Animal { name: string }
class Dog { name: string implements Animal {} }
class Rock { weight: int }

function lists(x: Animal[] | Dog[] | Rock[]) -> int {
    match (x) {
        own [Dog { name }] => { x; 1 },
//                              ^ user.Dog[] | user.Animal[]
        _ => 2,
    }
}

function tuples(x: (Animal, int) | (Dog, string) | (Rock, bool)) -> int {
    match (x) {
        own (Dog { name }, second) => { second; 1 },
//                                      ^^^^^^ int | string
        _ => 2,
    }
}
