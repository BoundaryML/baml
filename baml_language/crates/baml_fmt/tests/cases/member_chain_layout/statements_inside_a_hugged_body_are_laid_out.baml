function run(self) -> int {
    span.run(() -> {
        own t: map<string, SomeLongTypeName> = make_the_map_please(alpha_value, beta_value, gamma_v);
        own u = alpha.beta.gamma(one_argument).delta(two_argument).epsilon(three_argument).zeta(fourrr);
        t
    })
}
