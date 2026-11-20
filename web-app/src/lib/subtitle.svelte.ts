// The face's subtitle: what BMO says, or «what it heard» in italics.

class Subtitle {
  text = $state('');
  heard = $state(false);
  on = $state(false);
  #timer = 0;

  /** Shows `text` for the sentence's length (`ms`) plus a margin. */
  show(text: string, options: { heard?: boolean; ms?: number } = {}) {
    const clean = String(text || '').trim();
    if (!clean) return;
    this.heard = Boolean(options.heard);
    this.text = this.heard ? `«${clean}»` : clean;
    this.on = true;
    clearTimeout(this.#timer);
    const ms = Number(options.ms) || 0;
    this.#timer = window.setTimeout(() => { this.on = false; }, this.heard ? 3000 : ms + 1500);
  }
}

/** The one subtitle of the app. */
export const subtitle = new Subtitle();
