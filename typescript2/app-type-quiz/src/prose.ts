export interface Segment {
  text: string;
  code: boolean;
}

export function segments(text: string): Segment[] {
  const pieces = text.split('`');
  const closed = pieces.length % 2 === 1;
  return pieces
    .map((piece, at) => ({
      code: at % 2 === 1 && (closed || at < pieces.length - 1),
      text: piece,
    }))
    .filter((segment) => segment.text.length > 0);
}
