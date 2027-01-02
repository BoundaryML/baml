type Searcher = (query: string, max_results?: int) -> int throws never
type NarrowSearcher = (query: string, filter?: string?) -> string[] throws never

global TestClient = openai.ResponsesClient.new();

function DefaultFilter() -> string {
  "none"
}

function Search(query: string, max_results: int = 10, filter: string = "none") -> int {
  max_results
}

function SearchDocs(
  query: string,
  max_results: int = 10,
  filter: string? = null,
  chunk_size: int = query.length(),
) -> string[] {
  [query]
}

function UseNamedDefaults() -> int {
  Search(query = "cats", max_results = 5, filter = "recent")
}

function UseMixedArgs() -> int {
  Search("dogs", max_results = 3, filter = "all")
}

function UseRequiredByName() -> string[] {
  SearchDocs(query = "birds")
}

function UseOptionalDropping() -> string[] {
  own narrowed: NarrowSearcher = SearchDocs
  narrowed("cats", filter = "recent")
}

function HostEntry(query: string, max_results: int = 10, filter: string? = null) -> int {
  if (filter == null) {
    max_results
  } else {
    max_results + 100
  }
}

function AskDocs_spec(query: string, max_results: int, filter: string) -> ai.FunctionSpec<string> {
  ai.FunctionSpec<string> {
    spec_name: "AskDocs",
    target_function: AskDocs,
    args: { "query": query, "max_results": max_results, "filter": filter },
    default_client: ai.clients.resolve(openai.ResponsesClient.new()),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: root.spec_support.prompt_template`${query} ${max_results} ${filter}`,
  }
}

function AskDocs(query: string, max_results: int, filter: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
  AskDocs_spec(query = query, max_results = max_results, filter = filter).call(client = own client, on_event = own on_event)
}

class SearchService {
  base: string

  function Run(self, query: string, limit: int = 20) -> int {
    Search(query = query, max_results = limit, filter = self.base)
  }

  function Docs(self, query: string, filter: string? = null) -> string[] {
    SearchDocs(query, filter = filter)
  }
}
