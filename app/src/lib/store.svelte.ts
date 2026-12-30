import { api, type Added, type Initial, type Mix, type Notice, type Sfx, type Snapshot } from "./api";

interface Toast {
  key: number;
  important: boolean;
  text: string;
}

/** 画面全体で使う状態 */
class Store {
  initial = $state.raw<Initial>();
  live = $state.raw<Snapshot>();
  sfx = $state<Sfx[]>([]);
  mix = $state<Mix>();
  toasts = $state<Toast[]>([]);
  /** 最近の出来事(診断に表示) */
  history = $state<string[]>([]);
  setupOpen = $state(false);
  quitOpen = $state(false);

  #lastNotice = 0;
  #nextToast = 0;
  /** つまみを動かしている間は、エンジンからの値で上書きしない */
  #editingUntil = 0;
  #sending = false;
  #waiting: { mix: Mix; save: boolean } | undefined;

  async start() {
    const initial = await api.initial();
    this.initial = initial;
    this.sfx = initial.sfx;
    this.mix = initial.settings.mix;
    this.setupOpen = !initial.settings.setupDone;
    for (const problem of initial.problems) this.toast(problem, true);
    await this.#poll();
  }

  async #poll() {
    // 窓を隠している間は、描く必要がないので頻度を落とす
    const wait = document.visibilityState === "visible" ? 66 : 1000;
    try {
      const { snapshot, notices } = await api.snapshot(this.#lastNotice);
      this.live = snapshot;
      if (performance.now() > this.#editingUntil) this.mix = snapshot.mix;
      this.#show(notices);
    } finally {
      setTimeout(() => this.#poll(), wait);
    }
  }

  #show(notices: Notice[]) {
    for (const notice of notices) {
      this.#lastNotice = notice.number;
      const time = new Date().toLocaleTimeString("ja-JP");
      this.history = [`${time} ${notice.text}`, ...this.history].slice(0, 100);
      this.toast(notice.text, notice.important);
    }
  }

  toast(text: string, important = false) {
    const key = this.#nextToast++;
    this.toasts.push({ key, important, text });
    if (this.toasts.length > 4) this.toasts.shift();
    setTimeout(() => this.dismiss(key), important ? 15000 : 5000);
  }

  dismiss(key: number) {
    this.toasts = this.toasts.filter((t) => t.key !== key);
  }

  /** 失敗したら理由を表示する。成功したかどうかを返す。 */
  async run(action: () => Promise<unknown>): Promise<boolean> {
    try {
      await action();
      return true;
    } catch (reason) {
      this.toast(String(reason), true);
      return false;
    }
  }

  /** 音量などを変える。`save` は、つまみを離したときだけ true にする。 */
  setMix(change: Partial<Mix>, save: boolean) {
    if (!this.mix) return;
    this.mix = { ...this.mix, ...change };
    this.#editingUntil = performance.now() + 500;
    this.#waiting = { mix: this.mix, save: save || (this.#waiting?.save ?? false) };
    void this.#send();
  }

  // 送信中に動かした分は、最後の値だけを送る
  async #send() {
    if (this.#sending) return;
    this.#sending = true;
    while (this.#waiting) {
      const { mix, save } = this.#waiting;
      this.#waiting = undefined;
      await this.run(() => api.setMix(mix, save));
    }
    this.#sending = false;
  }

  receive({ added, failed }: Added) {
    this.sfx.push(...added);
    if (added.length > 0) this.toast(`効果音を${added.length}件追加しました`);
    for (const reason of failed) this.toast(reason, true);
  }
}

export const store = new Store();
