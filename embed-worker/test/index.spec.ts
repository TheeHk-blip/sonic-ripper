import { env, createExecutionContext, waitOnExecutionContext, SELF } from 'cloudflare:test';
import { describe, it, expect } from 'vitest';
import worker from '../src/index';

const IncomingRequest = Request<unknown, IncomingRequestCfProperties>;

describe('embed worker', () => {
	it('returns 404 on unknown paths', async () => {
		const request = new IncomingRequest('http://example.com/');
		const ctx = createExecutionContext();
		const response = await worker.fetch(request, env, ctx);
		await waitOnExecutionContext(ctx);
		expect(response.status).toBe(404);
		expect(await response.text()).toBe('Not Found');
	});

	it('returns 400 when /embed has no valid video id', async () => {
		const response = await SELF.fetch('https://example.com/embed?v=!!!');
		expect(response.status).toBe(400);
		expect(await response.text()).toBe('Missing or invalid video id');
	});

	it('renders sanitized player HTML for a valid video id', async () => {
		const response = await SELF.fetch('https://example.com/embed?v=dQw4w9WgXcQ');
		expect(response.status).toBe(200);
		const body = await response.text();
		expect(body).toContain("videoId: 'dQw4w9WgXcQ'");
	});
});
