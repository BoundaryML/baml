export const SECTION_ATTR = 'data-ph-capture-attribute-section';

export function section(name: string) {
  return { [SECTION_ATTR]: name };
}
