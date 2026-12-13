/* Same-origin Engineering API client for Navigator.
 * Project identity and request cancellation are injected by the Workbench.
 */
export function createEngineeringTreeApi({ getSignal, getProjectId }) {
  async function requestJson(path, options) {
    const response = await fetch(path, {
      ...options,
      credentials: "same-origin",
      cache: "no-store",
      signal: getSignal()
    });
    if (!response.ok) {
      const detail = await response.text().catch(() => "");
      const error = new Error(detail || `HTTP ${response.status}`);
      error.status = response.status;
      throw error;
    }
    return response.json();
  }
  const getJson = (path) => requestJson(path, {
    method: "GET",
    headers: { "Accept": "application/json" }
  });
  const postJson = (path, body) => requestJson(path, {
    method: "POST",
    headers: { "Accept": "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(body)
  });
  function makeTreeUrl(parentId, offset = 0) {
    const query = new URLSearchParams({ parent_id: parentId, offset: String(offset), limit: "100" });
    return `/api/v1/projects/${encodeURIComponent(getProjectId())}/tree/children?${query}`;
  }
  return Object.freeze({ getJson, postJson, makeTreeUrl });
}
