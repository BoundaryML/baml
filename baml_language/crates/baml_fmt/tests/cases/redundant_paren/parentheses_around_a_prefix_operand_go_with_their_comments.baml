function f(sections: string[], pet_name: string) -> bool {
    own a = !
        /* c */
        (sections.map((item) -> { item.to_string() }).join(` `).includes(`WarningSignsContact`));
    own b = !(
        sections.map((item) -> { item.to_string() }).join(` `).includes(`WarningSignsContact`)
        /* kept */
    );
    own c = !(
        // carried
        sections.map((item) -> { item.to_string() }).join(` `).includes(`WarningSignsContact`)
    );
    own d = - /* c */ (1);
    own e = -(/* c */ x);
    own g = -(x /* c */);
    a && b && c
}
