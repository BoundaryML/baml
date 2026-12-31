// types.ts
export interface TestResult {
  result: Array<{ [key: string]: unknown }> | string | null;
  model_result_decoded: Array<{ [key: string]: unknown }> | null;
  input_token_count: number;
  output_token_count: number;
  latency: number;
  prompt: {
    messages: Array<
      { role: string } & (
        | { content: string }
        | { parts: Array<{ Text: string }> }
      )
    >;
    system?: string;
    parsed?: string;
    tools?: Array<Record<string, unknown>>;
  };
  id: string;
  valid: boolean;
  error:
    | null
    | [string]
    | [string, ...Array<{ [key: string]: { sub_error: string[] } }>];
  error_type: null | string;
  ground_truth: Record<string, Record<string, unknown[]>>;
  qualifier: 'FC' | 'baml' | 'bfcl' | 'FC-strict';
  model: string;
  test_type: string;
  baml_error: null | string;
}

export type BCFLFunction = {
  name: string;
  description: string;
  parameters?: {
    properties: Record<
      string,
      {
        type: string;
        [key: string]: unknown;
      }
    >;
    [key: string]: unknown;
  };
};

export interface Question {
  idx: number;
  test_type: string;
  question: string;
  function: BCFLFunction | BCFLFunction[];
}
