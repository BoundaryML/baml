use baml_library::{
    Any, Array, Baml, BamlStr, Handle, Json, JsonRef, Map, Ref, Str, Type, impls, root,
    root::objects::{Key, Mode, Odd, Size, Team, User},
};

use crate::Package;

fn user(name: String, friend: Option<User>) -> User {
    User {
        name: name.into(),
        age: None,
        tags: Vec::new(),
        friend: friend.map(Box::new),
    }
}

impl impls::root::objects::Box for Package {
    fn label(_t: Type, r#box: Ref<'_, root::objects::Box>, prefix: BamlStr) -> BamlStr {
        match r#box.item().cast::<i64>() {
            Some(number) => format!("{prefix}: {number}").into(),
            None => format!("{prefix}: something else").into(),
        }
    }
}

impl impls::root::objects::Namespace for Package {
    fn name_length(user: Ref<'_, User>) -> i64 {
        user.name().len() as i64
    }

    fn friend_name(user: Ref<'_, User>) -> Option<BamlStr> {
        Some(user.friend()?.name().keep())
    }

    fn older<'a>(a: Ref<'a, User>, b: Ref<'a, User>) -> Ref<'a, User> {
        if a.age() > b.age() { a } else { b }
    }

    fn grown_up<'a>(users: Ref<'a, Array<User>>) -> Vec<Ref<'a, User>> {
        let adults = users.iter().filter(|user| user.age() >= Some(18));
        adults.collect()
    }

    fn by_name<'a>(users: Ref<'a, Array<User>>) -> Vec<(Ref<'a, Str>, Ref<'a, User>)> {
        users.iter().map(|user| (user.name(), user)).collect()
    }

    fn total(teams: Ref<'_, Map<Str, Team>>) -> i64 {
        teams
            .iter()
            .map(|(_, team)| team.members().len() as i64)
            .sum()
    }

    fn new_team(name: BamlStr, size: i64) -> Team {
        let member = |i| user(format!("member {i}"), None);
        let members = (0..size).map(|i| User {
            friend: (i > 0).then(|| Box::new(member(i - 1))),
            ..member(i)
        });
        Team {
            name,
            members: members.collect(),
        }
    }

    fn odd(odd: Ref<'_, Odd>) -> Odd {
        Odd {
            r#type: format!("{0}{0}", odd.r#type()).into(),
            read: odd.clone_(),
            clone: odd.read_(),
            baml: odd.roots(),
            roots: odd.baml(),
        }
    }

    fn sum(tree: Ref<'_, Any>) -> i64 {
        match tree.cast::<i64>() {
            Some(number) => number,
            None => {
                let branches = tree.cast::<Array<Any>>().expect("a number or a list");
                branches.iter().map(Self::sum).sum()
            }
        }
    }

    fn type_of(value: Ref<'_, Any>) -> BamlStr {
        if let Some(user) = value.cast::<User>() {
            format!("the user {}", user.name()).into()
        } else if let Some(items) = value.cast::<Array<Any>>() {
            format!("{} items", items.len()).into()
        } else if let Some(text) = value.cast::<Str>() {
            format!("the text {text}").into()
        } else if value.is_null() {
            "null".into()
        } else {
            "something else".into()
        }
    }

    fn first<'a>(_t: Type, items: Ref<'a, Array<Any>>) -> Option<Ref<'a, Any>> {
        items.get(0)
    }

    fn replace<'a>(_t: Type, _items: Ref<'a, Array<Any>>, item: Ref<'a, Any>) -> Ref<'a, Any> {
        item
    }

    fn same_function<'a>(f: Ref<'a, Any>) -> Ref<'a, Any> {
        f
    }

    fn json_size(data: Ref<'_, Json>) -> i64 {
        match data.kind() {
            JsonRef::Map(map) => map.get("errors").map_or(0, |errors| errors.len() as i64),
            JsonRef::List(list) => list.len() as i64,
            _ => 0,
        }
    }

    fn json_wrap(data: Ref<'_, Json>) -> Json {
        let size = Json::Int(data.len() as i64);
        Json::Map(vec![("wrapped".into(), copy(data)), ("size".into(), size)])
    }

    fn rename<'s>(baml: &mut Baml<'s>, user: Handle<'s, User>, name: BamlStr) -> BamlStr {
        let old = baml.get(&user).name().keep();
        baml.get_mut(&user).set_name(name);
        old
    }

    fn set_friend<'s>(
        baml: &mut Baml<'s>,
        user: Handle<'s, User>,
        friend: Option<Handle<'s, User>>,
    ) {
        baml.get_mut(&user).set_friend(friend.as_ref());
    }

    fn edit_list<'s>(baml: &mut Baml<'s>, numbers: Handle<'s, Array<i64>>) -> Option<i64> {
        let mut numbers = baml.get_mut(&numbers);
        let last = numbers.pop();
        assert!(numbers.set(0, 10) || numbers.read().is_empty());
        assert!(numbers.insert(0, 0));
        last
    }

    fn edit_map<'s>(baml: &mut Baml<'s>, counts: Handle<'s, Map<Str, i64>>) -> Option<i64> {
        let mut counts = baml.get_mut(&counts);
        counts.insert("new".into(), 3);
        counts.remove("a".into())
    }

    fn remove_key<'s>(
        baml: &mut Baml<'s>,
        counts: Handle<'s, Map<Key, i64>>,
        key: Handle<'s, Key>,
    ) -> Option<i64> {
        baml.get_mut(&counts).remove(&key)
    }

    fn set_mode<'s>(
        baml: &mut Baml<'s>,
        counts: Handle<'s, Map<Mode, i64>>,
        mode: Mode,
        count: i64,
    ) {
        baml.get_mut(&counts).insert(mode, count);
    }

    fn count_sizes(sizes: Ref<'_, Array<Size>>) -> Vec<(Size, i64)> {
        let (small, large): (Vec<_>, Vec<_>) = sizes.iter().partition(|s| *s == Size::Small);
        vec![
            (Size::Small, small.len() as i64),
            (Size::Large, large.len() as i64),
        ]
    }

    fn move_size<'s>(
        baml: &mut Baml<'s>,
        counts: Handle<'s, Map<Size, i64>>,
        from: Size,
        to: Size,
    ) -> Option<i64> {
        let mut counts = baml.get_mut(&counts);
        let count = counts.remove(from)?;
        counts.insert(to, count);
        Some(count)
    }

    fn make_users<'s>(baml: &mut Baml<'s>, count: i64) -> Handle<'s, Array<User>> {
        let users = baml.alloc_owned(Vec::<User>::new());
        let mut last = None;
        for i in 0..count {
            let name = format!("user {i}").into();
            let tags = baml.alloc_owned(Vec::<BamlStr>::new());
            let user = User::new(baml, name, None, &tags, last.as_ref());
            baml.get_mut(&users).push(&user);
            last = Some(user);
            baml.allow_gc();
        }
        users
    }

    fn type_name<'s>(baml: &mut Baml<'s>, t: Type<'s>, _value: Handle<'s, Any>) -> BamlStr {
        t.display(baml).into()
    }
}

fn copy(data: Ref<'_, Json>) -> Json {
    match data.kind() {
        JsonRef::Null => Json::Null,
        JsonRef::Bool(value) => Json::Bool(value),
        JsonRef::Int(value) => Json::Int(value),
        JsonRef::Float(value) => Json::Float(value),
        JsonRef::BigInt(value) => Json::BigInt(value),
        JsonRef::String(value) => Json::String(value.keep()),
        JsonRef::List(list) => Json::List(list.iter().map(copy).collect()),
        JsonRef::Map(map) => Json::Map(map.iter().map(|(k, v)| (k.keep(), copy(v))).collect()),
    }
}
