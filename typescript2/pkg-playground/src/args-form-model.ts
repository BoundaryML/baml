import type {
  FieldSchema,
  FieldSchemaField,
  ParamSchema,
  TypeSchema,
} from './worker-protocol';

export type TypeLookup = (name: string) => TypeSchema | undefined;

export function typeLookupFrom(
  types: Record<string, TypeSchema> | undefined,
): TypeLookup {
  return (name) => types?.[name];
}

export function enumVariantOf(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined;
}

export function isPlainObject(
  value: unknown,
): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export type ResolvedRef =
  | { kind: 'class'; name: string; fields: FieldSchemaField[] }
  | { kind: 'enum'; name: string; values: string[] }
  | { kind: 'schema'; schema: FieldSchema }
  | undefined;

export function resolveRef(name: string, lookup: TypeLookup): ResolvedRef {
  const seen = new Set<string>();
  let current = name;
  for (;;) {
    if (seen.has(current)) return undefined;
    seen.add(current);
    const entry = lookup(current);
    if (entry === undefined) return undefined;
    if (entry.kind === 'class') {
      return { fields: entry.fields, kind: 'class', name: current };
    }
    if (entry.kind === 'enum') {
      return { kind: 'enum', name: current, values: entry.values };
    }
    if (entry.kind === 'alias') {
      if (entry.schema.type === 'ref') {
        current = entry.schema.name;
        continue;
      }
      return { kind: 'schema', schema: entry.schema };
    }
    return undefined;
  }
}

export function defaultValueForSchema(
  schema: FieldSchema,
  lookup: TypeLookup,
): unknown {
  return defaultValue(schema, lookup, new Set(), new Set());
}

const ALIAS_CYCLE: unique symbol = Symbol('alias cycle');

function defaultValue(
  schema: FieldSchema,
  lookup: TypeLookup,
  classPath: Set<string>,
  aliasPath: Set<string>,
): unknown {
  const value = seedValue(schema, lookup, classPath, aliasPath);
  return value === ALIAS_CYCLE ? null : value;
}

function seedValue(
  schema: FieldSchema,
  lookup: TypeLookup,
  classPath: Set<string>,
  aliasPath: Set<string>,
): unknown {
  switch (schema.type) {
    case 'string':
      return '';
    case 'int':
    case 'float':
    case 'bigint':
      return 0;
    case 'bool':
      return false;
    case 'null':
      return null;
    case 'literal':
      return schema.value;
    case 'enumVariant':
      return schema.value;
    case 'ref': {
      if (aliasPath.has(schema.name)) return ALIAS_CYCLE;
      const resolved = resolveRef(schema.name, lookup);
      if (resolved === undefined) return null;
      if (resolved.kind === 'enum') {
        return resolved.values.length > 0 ? resolved.values[0] : null;
      }
      if (resolved.kind === 'schema') {
        const next = new Set(aliasPath);
        next.add(schema.name);
        return seedValue(resolved.schema, lookup, classPath, next);
      }
      if (classPath.has(resolved.name)) {
        return {};
      }
      const nextClassPath = new Set(classPath);
      nextClassPath.add(resolved.name);
      const obj: Record<string, unknown> = {};
      for (const field of resolved.fields) {
        obj[field.name] = defaultValue(
          field.schema,
          lookup,
          nextClassPath,
          new Set(),
        );
      }
      return obj;
    }
    case 'list':
      return [];
    case 'map':
      return {};
    case 'tuple': {
      const slots = schema.elements.map((element) =>
        seedValue(element, lookup, classPath, aliasPath),
      );
      return slots.includes(ALIAS_CYCLE) ? ALIAS_CYCLE : slots;
    }
    case 'optional':
      return null;
    case 'union': {
      for (const variant of schema.variants) {
        const value = seedValue(variant, lookup, classPath, aliasPath);
        if (value !== ALIAS_CYCLE) return value;
      }
      return schema.variants.length > 0 ? ALIAS_CYCLE : null;
    }
    case 'media':
    case 'unsupported':
      return null;
    default:
      return null;
  }
}

export function valueMatchesSchema(
  value: unknown,
  schema: FieldSchema,
  lookup: TypeLookup,
): boolean {
  return matches(value, schema, lookup, new Set());
}

function matches(
  value: unknown,
  schema: FieldSchema,
  lookup: TypeLookup,
  seen: Set<string>,
): boolean {
  switch (schema.type) {
    case 'string':
      return typeof value === 'string';
    case 'int':
      return typeof value === 'number' && Number.isInteger(value);
    case 'float':
    case 'bigint':
      return typeof value === 'number' || typeof value === 'bigint';
    case 'bool':
      return typeof value === 'boolean';
    case 'null':
      return value === null;
    case 'literal':
      return value === schema.value;
    case 'enumVariant':
      return value === schema.value;
    case 'ref': {
      if (seen.has(schema.name)) return false;
      const resolved = resolveRef(schema.name, lookup);
      if (resolved === undefined) return true;
      if (resolved.kind === 'enum') {
        return typeof value === 'string' && resolved.values.includes(value);
      }
      if (resolved.kind === 'schema') {
        const next = new Set(seen);
        next.add(schema.name);
        return matches(value, resolved.schema, lookup, next);
      }
      return isPlainObject(value);
    }
    case 'list':
      return Array.isArray(value);
    case 'map':
      return isPlainObject(value);
    case 'tuple':
      return (
        Array.isArray(value) &&
        value.length === schema.elements.length &&
        schema.elements.every((element, i) =>
          matches(value[i], element, lookup, new Set()),
        )
      );
    case 'optional':
      return value === null || matches(value, schema.inner, lookup, seen);
    case 'union':
      return schema.variants.some((v) => matches(value, v, lookup, seen));
    case 'media':
    case 'unsupported':
      return true;
    default:
      return true;
  }
}

export function activeUnionVariant(
  value: unknown,
  variants: FieldSchema[],
  lookup: TypeLookup,
): number {
  return variants.findIndex((v) => valueMatchesSchema(value, v, lookup));
}

export function schemaLabel(schema: FieldSchema): string {
  switch (schema.type) {
    case 'media':
      return schema.kind;
    case 'literal':
      return JSON.stringify(schema.value) ?? 'literal';
    case 'ref':
      return schema.name.split('.').pop() ?? schema.name;
    case 'enumVariant':
      return `${schema.name.split('.').pop() ?? schema.name}.${schema.value}`;
    case 'list':
      return `${schemaLabel(schema.item)}[]`;
    case 'map':
      return 'map';
    case 'tuple':
      return schema.elements.length === 1
        ? `(${schemaLabel(schema.elements[0])},)`
        : `(${schema.elements.map(schemaLabel).join(', ')})`;
    case 'optional':
      return `${schemaLabel(schema.inner)}?`;
    case 'union':
      return schema.variants.map(schemaLabel).join(' | ');
    case 'unsupported':
      return schema.display;
    default:
      return schema.type;
  }
}

export function isRawJsonSchema(
  schema: FieldSchema,
  lookup: TypeLookup,
): boolean {
  switch (schema.type) {
    case 'unsupported':
    case 'media':
      return true;
    case 'ref': {
      const resolved = resolveRef(schema.name, lookup);
      if (resolved === undefined) return true;
      return resolved.kind === 'schema'
        ? isRawJsonSchema(resolved.schema, lookup)
        : false;
    }
    case 'string':
    case 'int':
    case 'float':
    case 'bool':
    case 'null':
    case 'bigint':
    case 'literal':
    case 'enumVariant':
    case 'list':
    case 'map':
    case 'tuple':
    case 'optional':
    case 'union':
      return false;
    default:
      return true;
  }
}

export function reconcileArgs(
  args: Record<string, unknown>,
  params: ParamSchema[],
  lookup: TypeLookup,
): Record<string, unknown> {
  const paramsByName = new Map(params.map((param) => [param.name, param]));
  let reconciled = mapObject(args, (key, value) => {
    const param = paramsByName.get(key);
    return param === undefined
      ? value
      : reconcileValue(value, param.schema, lookup, new Set(), new Set());
  });

  for (const param of params) {
    if (!(param.name in reconciled) && !param.hasDefault) {
      if (reconciled === args) reconciled = { ...args };
      reconciled[param.name] = defaultValueForSchema(param.schema, lookup);
    }
  }

  return reconciled;
}

function reconcileValue(
  value: unknown,
  schema: FieldSchema,
  lookup: TypeLookup,
  aliasPath: Set<string>,
  classPath: Set<string>,
): unknown {
  if (!reconcilable(value, schema, lookup, new Set())) {
    return defaultValue(schema, lookup, classPath, aliasPath);
  }

  switch (schema.type) {
    case 'ref': {
      if (aliasPath.has(schema.name)) return value;
      const resolved = resolveRef(schema.name, lookup);
      if (resolved === undefined) return value;
      if (resolved.kind === 'enum') return value;
      if (resolved.kind === 'schema') {
        const next = new Set(aliasPath);
        next.add(schema.name);
        return reconcileValue(value, resolved.schema, lookup, next, classPath);
      }
      if (!isPlainObject(value)) return value;
      const recursiveClass = classPath.has(resolved.name);
      const nextClassPath = new Set(classPath);
      nextClassPath.add(resolved.name);
      const fieldSchemas = new Map(
        resolved.fields.map((f) => [f.name, f.schema]),
      );
      let reconciled = mapObject(value, (key, fieldValue) => {
        const fieldSchema = fieldSchemas.get(key);
        return fieldSchema === undefined
          ? fieldValue
          : reconcileValue(
              fieldValue,
              fieldSchema,
              lookup,
              new Set(),
              nextClassPath,
            );
      });
      if (!recursiveClass) {
        for (const field of resolved.fields) {
          if (!(field.name in reconciled)) {
            if (reconciled === value) reconciled = { ...value };
            reconciled[field.name] = defaultValue(
              field.schema,
              lookup,
              nextClassPath,
              new Set(),
            );
          }
        }
      }
      return reconciled;
    }
    case 'list': {
      if (!Array.isArray(value)) return value;
      const items = value.map((item) =>
        reconcileValue(item, schema.item, lookup, new Set(), classPath),
      );
      return items.some((item, i) => item !== value[i]) ? items : value;
    }
    case 'tuple': {
      if (!Array.isArray(value)) return value;
      const slots = value.map((slot, i) =>
        reconcileValue(slot, schema.elements[i], lookup, new Set(), classPath),
      );
      return slots.some((slot, i) => slot !== value[i]) ? slots : value;
    }
    case 'map': {
      if (!valueMatchesSchema(value, schema, lookup)) return value;
      return mapObject(value as Record<string, unknown>, (_key, entry) =>
        reconcileValue(entry, schema.value, lookup, new Set(), classPath),
      );
    }
    case 'optional':
      return value === null
        ? value
        : reconcileValue(value, schema.inner, lookup, aliasPath, classPath);
    case 'union': {
      const active = schema.variants.findIndex((v) =>
        valueMatchesSchema(value, v, lookup),
      );
      return active === -1
        ? defaultValue(schema, lookup, classPath, aliasPath)
        : reconcileValue(
            value,
            schema.variants[active],
            lookup,
            aliasPath,
            classPath,
          );
    }
    default:
      return value;
  }
}

function reconcilable(
  value: unknown,
  schema: FieldSchema,
  lookup: TypeLookup,
  seen: Set<string>,
): boolean {
  switch (schema.type) {
    case 'tuple':
      return Array.isArray(value) && value.length === schema.elements.length;
    case 'ref': {
      if (seen.has(schema.name)) break;
      const resolved = resolveRef(schema.name, lookup);
      if (resolved?.kind !== 'schema') break;
      const next = new Set(seen);
      next.add(schema.name);
      return reconcilable(value, resolved.schema, lookup, next);
    }
    case 'optional':
      return value === null || reconcilable(value, schema.inner, lookup, seen);
    default:
      break;
  }
  return valueMatchesSchema(value, schema, lookup);
}

function mapObject(
  obj: Record<string, unknown>,
  map: (key: string, value: unknown) => unknown,
): Record<string, unknown> {
  let changed = false;
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(obj)) {
    const next = map(key, value);
    if (next !== value) changed = true;
    out[key] = next;
  }
  return changed ? out : obj;
}
