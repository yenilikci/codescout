import { expect, it } from 'vitest';
import { shortPath, toRows } from './code.ts';

it('numbers lines and separates matches', () => {
    expect(toRows('fn \ue000send\ue001_\ue000retry\ue001() {\n}', 7)).toEqual([
        {
            number: 7,
            parts: [
                { text: 'fn ', match: false },
                { text: 'send', match: true },
                { text: '_', match: false },
                { text: 'retry', match: true },
                { text: '() {', match: false },
            ],
        },
        { number: 8, parts: [{ text: '}', match: false }] },
    ]);
});

it('folds long runs of blank lines but keeps the numbers after them', () => {
    expect(toRows('a\n\nb\n\n\n\nc', 1).map((row) => row.number)).toEqual([1, 2, 3, null, 7]);
});

it('shortens long paths only', () => {
    expect(shortPath('/home/me/projects/app/src/lib/retry.ts')).toBe('…/app/src/lib/retry.ts');
    expect(shortPath('/app/retry.ts')).toBe('/app/retry.ts');
});
