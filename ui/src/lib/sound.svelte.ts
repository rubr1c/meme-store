/** Plays sounds from the grid: one at a time, started and stopped from a tile's play button. */
class SoundPlayer {
  /** The meme that is playing. */
  id = $state<number | null>(null);
  /** How far in it is, 0 to 1. */
  progress = $state(0);
  #audio: HTMLAudioElement | undefined;

  toggle(id: number, src: string | undefined) {
    if (this.id === id || !src) return this.stop();
    this.stop();
    const a = new Audio(src);
    this.#audio = a;
    this.id = id;
    a.ontimeupdate = () => {
      if (this.#audio === a) this.progress = a.duration ? a.currentTime / a.duration : 0;
    };
    a.onended = a.onerror = () => {
      if (this.#audio === a) this.stop();
    };
    a.play().catch(() => this.#audio === a && this.stop());
  }

  stop() {
    this.#audio?.pause();
    this.#audio = undefined;
    this.id = null;
    this.progress = 0;
  }
}

export const sound = new SoundPlayer();
