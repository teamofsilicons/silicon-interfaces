// Every teamofsilicons.com address this site uses. Each is read from the server's environment when
// a page is served, never built in, so the same site works for any organization.
export const interfacesBackend = () => address('SILICON_INTERFACES_BACKEND_URL','https://backend.interfaces.teamofsilicons.com');
export const developersSite = () => address('SILICON_DEVELOPERS_URL','https://developers.teamofsilicons.com');
export const teamSite = () => address('SILICON_TEAM_URL','https://teamofsilicons.com');

function address(name, standard) {
  const value = (process.env[name]?.trim() || standard).replace(/\/+$/,'');
  // The error never repeats the value: a mistyped address can contain a password.
  const refused = new Error(`${name} must be an https:// address (http:// only for localhost).`);
  let url;
  try { url = new URL(value); } catch { throw refused; }
  const local = /^(localhost|.+\.localhost|127\.\d+\.\d+\.\d+|\[::1\])$/.test(url.hostname);
  if (!(url.protocol === 'https:' || (url.protocol === 'http:' && local)) || url.username || url.password || url.search || url.hash) throw refused;
  return value;
}
