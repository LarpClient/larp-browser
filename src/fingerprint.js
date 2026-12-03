// Larp: fingerprinting protection (Ustawienia -> Prywatność). Added to every page
// only when the setting is on. Hides or blurs details sites use to recognise this
// computer without cookies: GPU model, CPU cores, RAM, language list, canvas pixels.
(() => {
  const seed = __FP_SEED__ >>> 0; // random per Larp session
  const def = (obj, prop, value) => {
    try { Object.defineProperty(obj, prop, { get: () => value, configurable: true }); } catch (e) {}
  };
  // common values instead of the real ones
  def(Navigator.prototype, 'hardwareConcurrency', 4);
  def(Navigator.prototype, 'deviceMemory', 8);
  try { const lang = navigator.language; def(Navigator.prototype, 'languages', Object.freeze([lang])); } catch (e) {}

  // WebGL: no real GPU vendor / model
  for (const C of [window.WebGLRenderingContext, window.WebGL2RenderingContext]) {
    if (!C) continue;
    const getParameter = C.prototype.getParameter;
    C.prototype.getParameter = function (p) {
      if (p === 0x9245) return 'Google Inc.'; // UNMASKED_VENDOR_WEBGL
      if (p === 0x9246) return 'ANGLE (Generic GPU)'; // UNMASKED_RENDERER_WEBGL
      return getParameter.call(this, p);
    };
    const getExtension = C.prototype.getExtension;
    C.prototype.getExtension = function (name) {
      if (String(name).toLowerCase() === 'webgl_debug_renderer_info') return null;
      return getExtension.call(this, name);
    };
  }

  // Canvas: invisible noise in read-back pixels (same within a session, different
  // between sessions), so the canvas "hash" doesn't identify this computer.
  const noise = (data) => {
    let s = seed || 1;
    for (let i = 0; i < data.length; i += 4) {
      s ^= s << 13; s ^= s >>> 17; s ^= s << 5;
      if ((s & 31) === 0) data[i] ^= 1; // flips the lowest bit of ~3% of red values
    }
  };
  const getImageData = CanvasRenderingContext2D.prototype.getImageData;
  CanvasRenderingContext2D.prototype.getImageData = function (...a) {
    const img = getImageData.apply(this, a);
    noise(img.data);
    return img;
  };
  const blurred = (canvas) => {
    try {
      const c = document.createElement('canvas');
      c.width = canvas.width; c.height = canvas.height;
      const ctx = c.getContext('2d');
      ctx.drawImage(canvas, 0, 0);
      if (c.width && c.height) {
        const img = getImageData.call(ctx, 0, 0, c.width, c.height);
        noise(img.data);
        ctx.putImageData(img, 0, 0);
      }
      return c;
    } catch (e) { return canvas; }
  };
  const toDataURL = HTMLCanvasElement.prototype.toDataURL;
  HTMLCanvasElement.prototype.toDataURL = function (...a) { return toDataURL.apply(blurred(this), a); };
  const toBlob = HTMLCanvasElement.prototype.toBlob;
  HTMLCanvasElement.prototype.toBlob = function (...a) { return toBlob.apply(blurred(this), a); };
})();
