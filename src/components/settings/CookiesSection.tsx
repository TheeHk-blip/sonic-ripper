import { memo, useEffect, useRef, useState } from 'react';
import { useAppSettings } from '../../context/AppSettingsContext';

const COOKIE_DRAFT_FLUSH_MS = 350;

function CookiesSection() {
  const { settings, settingsRef, updateSettings } = useAppSettings();
  const [isEditingCookies, setIsEditingCookies] = useState(false);

  const savedCookies = settings.youtubeCookies ?? '';
  const [draftState, setDraftState] = useState<{ base: string; value: string } | null>(null);
  const cookiesDraft =
    draftState && draftState.base === savedCookies ? draftState.value : savedCookies;

  const flushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingValueRef = useRef<string | null>(null);

  const flushCookies = (value?: string) => {
    if (flushTimerRef.current) {
      clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    const next = value ?? pendingValueRef.current;
    pendingValueRef.current = null;
    if (next === null) return;
    setDraftState(null);
    const current = settingsRef.current;
    if ((current.youtubeCookies ?? '') === next) return;
    updateSettings({ ...current, youtubeCookies: next });
  };

  useEffect(() => {
    return () => {
      if (flushTimerRef.current) clearTimeout(flushTimerRef.current);
    };
  }, []);

  const handleCookiesChange = (nextValue: string) => {
    setDraftState({ base: savedCookies, value: nextValue });
    pendingValueRef.current = nextValue;
    if (flushTimerRef.current) clearTimeout(flushTimerRef.current);
    flushTimerRef.current = setTimeout(() => flushCookies(), COOKIE_DRAFT_FLUSH_MS);
  };

  const hasPastedCookies = !!cookiesDraft.trim();

  return (
    <div className="mt-6 pt-6">
      <label className="block text-sm uppercase tracking-[0.2em] text-gold mb-2 font-semibold">
        Bypass YouTube Bot Block
      </label>

      <div className="flex flex-col gap-4">
        <div>
          <p className="text-[9px] md:text-xs text-rust mb-3 leading-relaxed">
            Extract session cookies automatically from your active browser profile.
          </p>
          <select
            id="browser-cookies-select"
            value={settings.cookiesFromBrowser || ''}
            onChange={e =>
              updateSettings({ ...settings, cookiesFromBrowser: e.target.value || undefined })
            }
            className="w-full p-3 text-[10px] text-charcoal transition-all cursor-pointer"
          >
            <option value="">-- None (Use Manual Paste) --</option>
            <option value="chrome">Google Chrome</option>
            <option value="firefox">Mozilla Firefox</option>
            <option value="safari">Apple Safari</option>
            <option value="edge">Microsoft Edge</option>
            <option value="brave">Brave Browser</option>
            <option value="opera">Opera</option>
            <option value="vivaldi">Vivaldi</option>
          </select>
        </div>

        {!settings.cookiesFromBrowser && (
          <div>
            <span className="block text-xs uppercase tracking-[0.2em] mb-2 font-semibold">
              Or Paste Netscape Cookies
            </span>
            {hasPastedCookies && !isEditingCookies ? (
              <div className="p-4 rounded-none flex flex-col gap-2">
                <span className="block text-xs uppercase tracking-wide text-gold font-bold">
                  Cookies Saved
                </span>
                <p className="text-xs text-cream/50 leading-relaxed">
                  A pasted Netscape cookies file is stored and will be used for authenticated
                  requests.
                </p>
                <div className="flex gap-2 mt-1">
                  <button
                    type="button"
                    onClick={() => setIsEditingCookies(true)}
                    className="px-3 py-1.5 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer"
                  >
                    Replace
                  </button>
                  <button
                    type="button"
                    onClick={() => flushCookies('')}
                    className="px-3 py-1.5 bg-rust/40 rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer"
                  >
                    Clear
                  </button>
                </div>
              </div>
            ) : (
              <>
                <p className="text-xs mb-3 leading-relaxed">
                  Manually paste your Netscape cookies file text if browser extraction is not
                  available on your current device setup.
                </p>
                <textarea
                  id="cookies-text-input"
                  value={cookiesDraft}
                  onChange={e => handleCookiesChange(e.target.value)}
                  onBlur={() => flushCookies()}
                  placeholder={`# Netscape HTTP Cookie File .youtube.com\tTRUE\t/\tTRUE\t1791234567\t__Secure-3PSID\tAIzaSy...`}
                  rows={5}
                  className="w-full p-3 bg-charcoal border-2 border-rust/30 rounded-md text-[10px] placeholder-cream/30 focus:outline-none focus:border-olive/40 transition-all"
                />
                {hasPastedCookies && (
                  <button
                    type="button"
                    onClick={() => {
                      flushCookies();
                      setIsEditingCookies(false);
                    }}
                    className="mt-2 text-[10px] uppercase tracking-wider underline text-cream/60 cursor-pointer"
                  >
                    Done
                  </button>
                )}
              </>
            )}
          </div>
        )}

        {settings.cookiesFromBrowser && (
          <div className="p-4 rounded-none flex flex-col justify-center">
            <span className="block text-xs uppercase tracking-wide text-gold mb-1 font-bold">
              Browser Extract Mode: {settings.cookiesFromBrowser.toUpperCase()}
            </span>
            <p className="text-xs text-cream/50 leading-relaxed">
              The download engine will dynamically parse cookies from your active{' '}
              {settings.cookiesFromBrowser} profile on request.
            </p>
            <p className="text-xs text-gold/80 leading-relaxed mt-2">
              <strong>Tip:</strong> if downloads intermittently fail to read cookies, close{' '}
              {settings.cookiesFromBrowser} first — it locks its cookie database while running,
              which can block extraction.
            </p>
          </div>
        )}
      </div>
    </div>
  );
}

export default memo(CookiesSection);
