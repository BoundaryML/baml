export interface Author {
  name: string;
  imageUrl?: string;
  linkedin?: string;
}

export interface OpenGraph {
  title?: string;
  type?: string;
  image?:
    | string
    | {
        url: string;
        secure_url?: string;
        type?: string;
        width?: number;
        height?: number;
        alt?: string;
      };
  url?: string;

  audio?:
    | string
    | {
        url: string;
        secure_url?: string;
        type?: string;
      };
  description?: string;
  determiner?: 'a' | 'an' | 'the' | '' | 'auto';
  locale?: string;
  locale_alternate?: string[];
  site_name?: string;
  video?:
    | string
    | {
        url: string;
        secure_url?: string;
        type?: string;
        width?: number;
        height?: number;
      };

  article_published_time?: string;
  article_modified_time?: string;
  article_expiration_time?: string;
  article_author?: string | string[];
  article_section?: string;
  article_tag?: string[];

  profile_first_name?: string;
  profile_last_name?: string;
  profile_username?: string;
  profile_gender?: string;

  video_actor?: string[];
  video_actor_role?: string;
  video_director?: string[];
  video_writer?: string[];
  video_duration?: number;
  video_release_date?: string;
  video_tag?: string[];

  video_series?: string;
}

export interface Post {
  title: string;
  description: string;
  slug: string;
  date: string;
  tags: string[];
  body: string;
  isPublished?: boolean;
  lastModified?: number;
  author?: Author;
  og?: OpenGraph;
}
