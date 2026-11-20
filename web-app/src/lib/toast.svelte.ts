// A short message over the tab bar («Guardado ✓», errors).

class Toast {
  text = $state('');
  error = $state(false);
  #timer = 0;

  /** Shows `text` for a few seconds (errors stay longer). */
  show(text: string, error = false) {
    this.text = text;
    this.error = error;
    clearTimeout(this.#timer);
    this.#timer = window.setTimeout(() => { this.text = ''; }, error ? 6000 : 2500);
  }
}

/** The app's toast. */
export const toast = new Toast();
