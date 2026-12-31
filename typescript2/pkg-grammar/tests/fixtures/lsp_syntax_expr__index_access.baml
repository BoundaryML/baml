class Foo {
    name: string
    age: int
}

global foo = Foo {
    name: "John",
    age: 2,
};
global name = foo.name;
global misspelling = foo.names;
global nonsense = foo.name.field;

global array_access_1 = [1, 2, 3][0];
global array_access_2 = [1,2, 3]["hi"];
global array_access_3 = [1,2, 3][foo.age];
global array_access_4 = [1,2, 3][foo.name];

// error: Error validating: Class Foo has no field names
//   -->  expr/access.baml:11
//    |
// 10 | own name = foo.name;
// 11 | own misspelling = foo.names;
//    |
// error: Error validating: Can only access fields on class instances
//   -->  expr/access.baml:12
//    |
// 11 | own misspelling = foo.names;
// 12 | own nonsense = foo.name.field;
//    |
// error: Error validating: Array index must be integer
//   -->  expr/access.baml:15
//    |
// 14 | own array_access_1 = [1, 2, 3][0];
// 15 | own array_access_2 = [1,2, 3]["hi"];
//    |
// error: Error validating: Array index must be integer
//   -->  expr/access.baml:17
//    |
// 16 | own array_access_3 = [1,2, 3][foo.age];
// 17 | own array_access_4 = [1,2, 3][foo.name];
//    |
