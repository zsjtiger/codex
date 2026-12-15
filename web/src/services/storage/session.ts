import { isDesktop, writeStoredToken } from "../desktop/desktop";

const SESSION_KEY = "codex.session";

let token: string | null = null;

/** The token kept in web storage. Used in browsers, and in the desktop app when no keychain is available. */
export function loadWebToken(): string | null {
  try {
    return localStorage.getItem(SESSION_KEY);
  } catch {
    return null;
  }
}

export function loadStoredToken(): string | null {
  // In the desktop app the token was read from the keychain at start-up (see main.tsx).
  if (isDesktop()) return token;
  return loadWebToken();
}

/** The desktop app keeps the token in the keychain; this sets it for the page's requests. */
export function useTokenInMemory(next: string | null): void {
  token = next;
}

export function getToken(): string | null {
  return token;
}

export function setToken(next: string | null): void {
  token = next;
  // The desktop app keeps the token in the keychain; web storage is the fallback when it is unavailable.
  if (isDesktop()) {
    writeStoredToken(next).catch(() => {
      try {
        if (next) localStorage.setItem(SESSION_KEY, next);
        else localStorage.removeItem(SESSION_KEY);
      } catch {
        // No storage at all: the token lasts for this window only.
      }
    });
    return;
  }
  try {
    if (next) localStorage.setItem(SESSION_KEY, next);
    else localStorage.removeItem(SESSION_KEY);
  } catch {
    // Storage can be unavailable (private mode); the token then lasts for this page only.
  }
}
