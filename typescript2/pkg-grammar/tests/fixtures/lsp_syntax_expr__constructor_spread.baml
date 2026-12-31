class MyClass {
    a: int
    b: string
}

global x = MyClass { a: 1, b: "2" };

global y = MyClass { a: 1, ...x };


global default_person = Person {
    name: "John Doe",
    age: 20,
    poem: "Never was there a man more plain."
};


class Person {
  name: string
  age: int
  poem: string
}
