use baml_client::{
    AsyncBaml, BamlStr, Func, Handle, Ref, RustObject, Str, Throws, impls,
    library::objects::{Team, User},
};

baml_client::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn first_word(user: Ref<'_, User>) -> BamlStr {
        user.name().split(' ').next().unwrap_or_default().into()
    }

    fn keep(counter: RustObject) -> RustObject {
        counter
    }

    fn rename_team(team: Ref<'_, Team>) -> Team {
        Team {
            name: format!("{} ({})", team.name(), team.members().len()).into(),
            members: Vec::new(),
        }
    }

    async fn shout<'s>(
        baml: &mut AsyncBaml<'s>,
        f: Handle<'s, Func<(Str,), Str>>,
    ) -> Result<BamlStr, Throws> {
        Ok(baml.call(&f, ("hello".into(),)).await?)
    }
}
