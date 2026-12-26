import {
    createClient,
    defineContract,
    get,
    type Client,
    type ClientOptions,
} from '@usevibejs/contract';
import type { InjectionKey } from '@usevibejs/ui';
import * as v from 'valibot';

const Count = v.object({ value: v.string(), count: v.number() });

const Hit = v.object({
    id: v.string(),
    path: v.string(),
    language: v.string(),
    kind: v.string(),
    name: v.string(),
    container: v.nullable(v.string()),
    start_line: v.number(),
    /** The line of the file that matches best. */
    line: v.number(),
    /** The code, with matches between the characters U+E000 and U+E001. */
    code: v.string(),
});

const Results = v.object({
    total: v.number(),
    hits: v.array(Hit),
    kinds: v.array(Count),
    languages: v.array(Count),
});

/** What `src/serve.rs` answers. Keep both in step. */
const contracts = {
    search: defineContract('/search', {
        find: get('/', {
            query: v.object({
                q: v.string(),
                kind: v.optional(v.string()),
                language: v.optional(v.string()),
            }),
            response: Results,
            errors: { INDEX_NOT_FOUND: 404, SEARCH_FAILED: 500, OPENSEARCH_UNREACHABLE: 503 },
        }),
    }),
};

export type Count = v.InferOutput<typeof Count>;
export type Hit = v.InferOutput<typeof Hit>;
export type Api = Client<typeof contracts>;

export const API: InjectionKey<Api> = Symbol('api');

/** Tests pass their own `fetch`. */
export const createApi = (fetch?: ClientOptions['fetch']): Api =>
    createClient(contracts, { baseUrl: '/api', fetch });
