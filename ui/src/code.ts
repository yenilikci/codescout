const MATCH_START = '\ue000';
const MATCH_END = '\ue001';

interface Part {
    text: string;
    match: boolean;
}

export interface Row {
    /** The line in the file, or `null` for a gap where lines were left out. */
    number: number | null;
    parts: Part[];
}

/** Splits marked code into numbered lines. Three or more blank lines become a gap. */
export function toRows(code: string, startLine: number): Row[] {
    const rows: Row[] = [];
    let blank: Row[] = [];
    const flush = () => {
        rows.push(...(blank.length > 2 ? [{ number: null, parts: [] }] : blank));
        blank = [];
    };
    for (const [index, line] of code.split('\n').entries()) {
        const row = { number: startLine + index, parts: toParts(line) };
        if (line.trim() === '') {
            blank.push(row);
        } else {
            flush();
            rows.push(row);
        }
    }
    flush();
    return rows;
}

function toParts(line: string): Part[] {
    return line
        .split(MATCH_START)
        .flatMap((piece, index) => {
            if (index === 0) return [{ text: piece, match: false }];
            const [match = '', rest = ''] = piece.split(MATCH_END);
            return [
                { text: match, match: true },
                { text: rest, match: false },
            ];
        })
        .filter((part) => part.text !== '');
}

/** The last parts of a path: enough to recognise a file in a narrow list. */
export function shortPath(path: string): string {
    const segments = path.split(/[/\\]/).filter(Boolean);
    return segments.length > 4 ? `…/${segments.slice(-4).join('/')}` : path;
}
