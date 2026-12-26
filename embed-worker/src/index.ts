export default {
	async fetch(request, env): Promise<Response> {
		if (request.method !== 'GET' && request.method !== 'HEAD') {
			return new Response('Method Not Allowed', {
				status: 405,
				headers: { Allow: 'GET, HEAD' },
			});
		}

		const url = new URL(request.url);

		if (url.pathname !== '/embed') {
			return new Response('Not Found', { status: 404 });
		}

		const rawVideoId = url.searchParams.get('v') ?? '';
		if (!/^[a-zA-Z0-9_-]{11}$/.test(rawVideoId)) {
			return new Response('Missing or invalid video id', { status: 400 });
		}
		const safeVideoId = rawVideoId;

		const clientIp = request.headers.get('CF-Connecting-IP') ?? 'unknown';
		try {
			const { success } = await env.EMBED_RATE_LIMITER.limit({ key: clientIp });
			if (!success) {
				return new Response('Too Many Requests', {
					status: 429,
					headers: {
						'Retry-After': '60',
						'Cache-Control': 'no-store',
					},
				});
			}
		} catch {
			return new Response('Service Unavailable', { status: 503 });
		}

		const html = `<!DOCTYPE html>
		<html lang="en">
		<head>
	  <meta charset="UTF-8">
	  <meta name="viewport" content="width=device-width, initial-scale=1.0">
	  <meta name="referrer" content="strict-origin-when-cross-origin">
	  <title>Sonic Player</title>
	  <style>
	    html, body { margin: 0; padding: 0; width: 100%; height: 100%; background: #000; overflow: hidden; }
	    #player { width: 100%; height: 100%; border: 0; }
	  </style>
			</head>
			<body>
	  <div id="player"></div>
	  <script src="https://www.youtube.com/iframe_api" onerror="window.parent.postMessage({ source: 'sonic-embed', type: 'error', data: null }, '*')"></script>
	  <script>
	    var player;
	    function send(type, data) {
	      window.parent.postMessage({ source: 'sonic-embed', type: type, data: data }, '*');
	    }

	    function onYouTubeIframeAPIReady() {
	      var playerVars = { autoplay: 1, rel: 0, playsinline: 1 };
	      if (location.origin && location.origin !== 'null') {
	        playerVars.origin = location.origin;
	      }
	      player = new YT.Player('player', {
	        host: 'https://www.youtube-nocookie.com',
	        videoId: '${safeVideoId}',
	        width: '100%',
	        height: '100%',
	        playerVars: playerVars,
	        events: {
	          onReady: function () { send('ready'); },
	          onStateChange: function (e) { send('state', e.data); },
	          onError: function (e) { send('error', e.data); }
	        }
	      });
	    }
	  </script>
		</body>
		</html>`;

		return new Response(html, {
			headers: {
				'Content-Type': 'text/html; charset=utf-8',
				'Content-Security-Policy':
					"frame-ancestors 'self' tauri://localhost http://tauri.localhost https://tauri.localhost http://localhost:1420",
				'Referrer-Policy': 'strict-origin-when-cross-origin',
				'X-Content-Type-Options': 'nosniff',
				'Cache-Control': 'public, max-age=300',
			},
		});
	},
} satisfies ExportedHandler<Env>;
