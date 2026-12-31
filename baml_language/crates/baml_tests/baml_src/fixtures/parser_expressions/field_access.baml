function FieldAccess(user: User) -> string {
  // Simple field access
  own name = user.name;

  // Nested field access
  own bio = user.profile.bio;

  // Deep nesting
  own theme = user.profile.settings.theme;

  // Field access then array index
  own firstTag = user.tags[0];

  return theme;
}

class User {
  name: string
  profile: Profile
  tags: string[]
}

class Profile {
  bio: string
  settings: Settings
}

class Settings {
  theme: string
}
