import { flushPromises, mount } from '@usevibejs/ui/testing';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App.vibe';
import { API, createApi, type Hit } from './api.ts';

const hit = (id: string, name: string): Hit => ({
    id,
    name,
    path: `/home/me/${id}.ts`,
    language: 'typescript',
    kind: 'function',
    container: null,
    start_line: 1,
    line: 2,
    code: `function ${name}() {\n  \ue000retry\ue001();\n}`,
});
const found = {
    total: 2,
    hits: [hit('a', 'first'), hit('b', 'second')],
    kinds: [{ value: 'function', count: 2 }],
    languages: [{ value: 'typescript', count: 2 }],
};

let requests: string[] = [];

/** The app at `address`, with an API that answers every request with `answer`. */
async function render(address: string, answer: () => Response) {
    window.history.replaceState(null, '', address);
    const api = createApi(async (input) => {
        requests.push(decodeURIComponent(input instanceof Request ? input.url : String(input)));
        return answer();
    });
    const wrapper = mount(App, { provide: { [API]: api }, attachTo: document.body });
    await flushPromises();
    return wrapper;
}

beforeEach(() => {
    requests = [];
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    Element.prototype.scrollIntoView = vi.fn<() => void>();
});
afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = '';
});

it('searches for the text in the address and shows the best result', async () => {
    const wrapper = await render('/?q=retry', () => Response.json(found));
    expect(requests).toHaveLength(1);
    expect(requests[0]).toContain('q=retry');
    expect(wrapper.get('[aria-current="true"]').text()).toContain('first');
    expect(wrapper.get('mark').text()).toBe('retry');
    expect(wrapper.get('[data-best]').text()).toContain('2');
});

it('waits for a pause in typing, then updates the address', async () => {
    const wrapper = await render('/', () => Response.json(found));
    await wrapper.get('input').setValue('re');
    await wrapper.get('input').setValue('retry');
    expect(requests).toHaveLength(0);
    vi.runAllTimers();
    await flushPromises();
    expect(requests).toHaveLength(1);
    expect(window.location.search).toBe('?q=retry');
});

it('moves through the results with the arrow keys', async () => {
    const wrapper = await render('/?q=retry', () => Response.json(found));
    await wrapper.get('input').trigger('keydown', { key: 'ArrowDown' });
    await flushPromises();
    expect(wrapper.get('[aria-current="true"]').text()).toContain('second');
    await wrapper.get('input').trigger('keydown', { key: 'ArrowDown' });
    await flushPromises();
    expect(wrapper.get('[aria-current="true"]').text()).toContain('second');
});

it('keeps a filter without results visible, so that it can be turned off', async () => {
    const none = { total: 0, hits: [], kinds: [], languages: [] };
    const wrapper = await render('/?q=retry&kind=class', () => Response.json(none));
    expect(wrapper.text()).toContain('Turn off a filter');
    await wrapper.get('[aria-label="Kind"] button').trigger('click');
    await flushPromises();
    expect(requests.at(-1)).not.toContain('kind');
});

it('says how to fix a missing index', async () => {
    const problem = {
        type: 'about:blank',
        title: 'Not Found',
        status: 404,
        code: 'INDEX_NOT_FOUND',
    };
    const wrapper = await render(
        '/?q=retry',
        () =>
            new Response(JSON.stringify(problem), {
                status: 404,
                headers: { 'content-type': 'application/problem+json' },
            }),
    );
    expect(wrapper.text()).toContain('codescout index');
});
