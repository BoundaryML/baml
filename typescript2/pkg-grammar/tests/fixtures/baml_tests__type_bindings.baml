interface Named {
  function name(self) -> string throws never;
}

interface Tagged {
  function tag(self) -> string throws never;
}

function RuntimeTypes(t: reflect.Type, view: reflect.TypeView) -> string? {
  type T = t;
  type V = view;
  type U extends Named = t else { return null };
  type W extends Named & Tagged = t else {
    return null;
  };

  own typed: T[] = [];
  own items: map<string, U> = {};
  own back = reflect.Type.of<T>();
  own decoded = baml.json.to<V>(1);
  back.to_string()
}
