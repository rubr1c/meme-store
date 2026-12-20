<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount } from "svelte";
  import { store, toast, confirm } from "./store.svelte";
  import { api, formatBytes, type BackupEntry, type BotSettings, type DiscordChannel, type DiscordGuild, type DiscordSettings } from "./api";

  let token = $state("");
  let connecting = $state(false);
  let guilds = $state<DiscordGuild[]>([]);
  let channels = $state<DiscordChannel[]>([]);
  let loadingChannels = $state(false);
  let settings = $state<DiscordSettings>({
    guild_id: null, guild_name: null, vault_channel_id: null, auto_upload: true, folder_root: "Discord", max_download_mb: 0, keep_watching: false, threads: true, shrink_big: true,
  });
  let watched = $state<Record<string, boolean>>({});
  let saving = $state(false);

  let st = $derived(store.discord);
  let cursorById = $derived(new Map((st?.channels ?? []).map((c) => [c.channel_id, c])));

  onMount(async () => {
    await store.refreshDiscord();
    if (st) {
      settings = { ...st.settings };
      watched = Object.fromEntries(st.channels.filter((c) => c.watch).map((c) => [c.channel_id, true]));
      if (st.connected) await loadGuilds();
    }
  });

  async function connect() {
    connecting = true;
    try {
      const me = await api.discordConnect(token);
      token = "";
      toast(`Connected as ${me.username}`, "success");
      await store.refreshDiscord();
      await loadGuilds();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      connecting = false;
    }
  }

  async function disconnect() {
    if (!(await confirm("Disconnect bot?", "The saved token is removed from Windows Credential Manager. Your library and import progress stay.", { confirmLabel: "Disconnect" }))) return;
    await api.discordDisconnect();
    guilds = [];
    channels = [];
    await store.refreshDiscord();
  }

  async function loadGuilds() {
    try {
      guilds = await api.discordGuilds();
      if (!settings.guild_id && guilds.length === 1) settings.guild_id = guilds[0].id;
      if (settings.guild_id) await loadChannels();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function loadChannels() {
    if (!settings.guild_id) return;
    loadingChannels = true;
    try {
      channels = await api.discordChannels(settings.guild_id);
      // First time this server is set up (no channel saved yet): tick everything.
      if (!channels.some((c) => cursorById.has(c.id))) setAll(true);
    } catch (e) {
      toast(String(e), "error");
      channels = [];
    } finally {
      loadingChannels = false;
    }
  }

  async function save() {
    if (!settings.guild_id) return toast("Pick a server first", "error");
    saving = true;
    try {
      settings.guild_name = guilds.find((g) => g.id === settings.guild_id)?.name ?? settings.guild_name;
      settings.max_download_mb = Math.max(0, Math.round(Number(settings.max_download_mb) || 0));
      const chosen = channels.filter((c) => watched[c.id]).map((c) => ({ id: c.id, name: c.name ?? c.id, type: c.type }));
      await api.discordSaveSettings($state.snapshot(settings), chosen);
      toast(chosen.length ? `Syncing ${chosen.length} channel${chosen.length > 1 ? "s" : ""}…` : "Saved", "success");
      await store.refreshDiscord();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      saving = false;
    }
  }

  async function rescan(id: string) {
    await api.discordRescanChannel(id);
    toast("Scanning the whole channel again (files you already have are skipped)");
    store.refreshDiscord();
  }

  async function downloadSkipped() {
    const n = await api.discordDownloadSkipped();
    toast(`Downloading ${n} skipped file${n === 1 ? "" : "s"} (big ones go last)`);
    store.refreshDiscord();
  }

  // ---- backups
  let backingUp = $state(false);
  let backups = $state<BackupEntry[] | null>(null);
  let loadingBackups = $state(false);
  let restoring = $state(false);

  async function backupNow() {
    backingUp = true;
    try {
      await api.discordBackupNow();
      toast("Library backed up to the vault channel", "success");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      backingUp = false;
      store.refreshDiscord();
    }
  }

  async function toggleBackups(on: boolean) {
    await api.discordSetBackupEnabled(on);
    store.refreshDiscord();
  }

  async function saveInterval(el: HTMLInputElement) {
    const days = Math.round(Number(el.value));
    if (!Number.isFinite(days) || days < 1 || days > 365) {
      toast("Pick between 1 and 365 days", "error");
      el.value = String(store.discord?.backup.interval_days ?? 7);
      return;
    }
    try {
      await api.discordSetBackupInterval(days);
      toast(days === 1 ? "Backing up every day" : `Backing up every ${days} days`, "success");
    } catch (e) {
      toast(String(e), "error");
    }
    store.refreshDiscord();
  }

  function nextBackup(b: { last_at: number | null; interval_days: number; pending_changes: number }): string {
    if (b.pending_changes <= 0) return "next one after your next change";
    if (!b.last_at) return "next one soon";
    const left = b.last_at + b.interval_days * 86_400_000 - Date.now();
    if (left <= 0) return "next one soon";
    const days = Math.ceil(left / 86_400_000);
    return days === 1 ? "next one within a day" : `next one in ${days} days`;
  }

  async function findBackups() {
    loadingBackups = true;
    try {
      backups = await api.discordListBackups();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      loadingBackups = false;
    }
  }

  async function restore(b: BackupEntry) {
    const ok = await confirm(
      "Restore this backup?",
      `Your tags, folders, text and Discord links are replaced with the backup from ${new Date(b.created_at).toLocaleString()}. ` +
        "Changes made after it are lost. Meme files missing on this computer are downloaded again from Discord.",
      { confirmLabel: "Restore", danger: true },
    );
    if (!ok) return;
    restoring = true;
    try {
      const n = await api.discordRestoreBackup(b.message_id);
      toast(n ? `Restored. Downloading ${n} meme file${n === 1 ? "" : "s"} from Discord…` : "Restored", "success", 6000);
      await store.refreshAll();
      await store.refreshDiscord();
      if (store.discord) settings = { ...store.discord.settings };
    } catch (e) {
      toast(String(e), "error");
    } finally {
      restoring = false;
    }
  }

  // ---- using the bot from inside Discord (these apply at once, no Save needed)
  let adding = $state(false);

  async function setCommands(patch: Partial<BotSettings>) {
    if (!st) return;
    try {
      await api.discordSetCommands({ ...st.commands.settings, ...patch });
    } catch (e) {
      toast(String(e), "error");
    }
    await store.refreshDiscord();
  }

  /** Open Discord's page that adds the bot to the user's own account. */
  async function addToAccount() {
    adding = true;
    try {
      const url = await api.discordUserInstall();
      await api.openUrl(url);
      toast("Discord opened in your browser: choose Authorize to finish", "info", 7000);
    } catch (e) {
      toast(`Discord didn't allow that: ${e}. In the Developer Portal, open Installation and tick User Install, then try again.`, "error", 12000);
    } finally {
      adding = false;
      store.refreshDiscord();
    }
  }

  function ago(ms: number | null) {
    if (!ms) return "never";
    const s = Math.round((Date.now() - ms) / 1000);
    if (s < 60) return "just now";
    if (s < 3600) return `${Math.round(s / 60)} min ago`;
    return new Date(ms).toLocaleString();
  }

  let textChannels = $derived(channels.filter((c) => c.type === 0 || c.type === 5));
  let otherChannels = $derived(channels.filter((c) => c.type !== 0 && c.type !== 5));
  let checkedCount = $derived(channels.filter((c) => watched[c.id]).length);
  let allChecked = $derived(channels.length > 0 && checkedCount === channels.length);

  function setAll(on: boolean) {
    watched = Object.fromEntries(channels.map((c) => [c.id, on]));
  }
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.showDiscord = false)}>
  <div class="panel">
    <div class="head">
      <h3><Icon name="discord" size={18} /> Discord</h3>
      <button class="ghost icon" onclick={() => (store.showDiscord = false)}><Icon name="x" /></button>
    </div>

    <!-- 1. Bot -->
    <section>
      <div class="step">1 · Bot</div>
      {#if st?.connected && st.bot}
        <div class="row">
          <span class="ok-dot"></span>
          Connected as <b>{st.bot.username}</b>
          <div class="spacer"></div>
          {#if st.invite_url}
            <button onclick={() => api.openUrl(st!.invite_url!)}><Icon name="external" size={13} />Invite to a server</button>
          {/if}
          <button class="ghost" onclick={disconnect}>Disconnect</button>
        </div>
      {:else}
        <ol class="help">
          <li>Open the <button class="linkish" onclick={() => api.openUrl("https://discord.com/developers/applications")}>Discord Developer Portal</button>, create an application, then go to <b>Bot</b>.</li>
          <li>Turn on <b>Message Content Intent</b> (needed to see attachments).</li>
          <li>Click <b>Reset Token</b> and paste it here. It's stored in Windows Credential Manager, not in the library.</li>
        </ol>
        <form class="row" onsubmit={(e) => { e.preventDefault(); connect(); }}>
          <input type="password" placeholder="Bot token" bind:value={token} autocomplete="off" />
          <button class="primary" disabled={connecting || !token.trim()}>{connecting ? "Connecting…" : "Connect"}</button>
        </form>
        {#if st?.sync.last_error}<div class="err">{st.sync.last_error}</div>{/if}
      {/if}
    </section>

    {#if st?.connected}
      <!-- 2. Server & channels -->
      <section>
        <div class="step">2 · Server and channels to import</div>
        <div class="row">
          <select bind:value={settings.guild_id} onchange={() => { watched = {}; loadChannels(); }}>
            <option value={null}>Choose a server…</option>
            {#each guilds as g (g.id)}<option value={g.id}>{g.name}</option>{/each}
          </select>
          <button class="ghost icon" title="Reload" onclick={loadGuilds}><Icon name="refresh" size={14} /></button>
        </div>
        {#if guilds.length === 0}
          <p class="faint small">The bot isn't in any server yet — use "Invite to a server" above.</p>
        {/if}
        {#if loadingChannels}
          <p class="faint small">Loading channels…</p>
        {:else if settings.guild_id && channels.length}
          <div class="row pick">
            <label class="check all">
              <input
                type="checkbox"
                checked={allChecked}
                indeterminate={checkedCount > 0 && !allChecked}
                onchange={() => setAll(!allChecked)}
              />
              Select all
            </label>
            <span class="faint small">{checkedCount} of {channels.length} selected</span>
          </div>
          <div class="channels">
            {#each [...textChannels, ...otherChannels] as c (c.id)}
              {@const cur = cursorById.get(c.id)}
              <label class="chan">
                <input type="checkbox" bind:checked={watched[c.id]} />
                <span class="cname">#{c.name}</span>
                {#if c.type === 15 || c.type === 16}<span class="kind" title="A forum: every post in it is imported">forum</span>{/if}
                {#if cur && (cur.found || cur.backfill_done)}
                  <span class="faint small">
                    {cur.downloaded}/{cur.found} downloaded{cur.backfill_done ? "" : " · importing…"}
                  </span>
                  <button class="ghost tiny" type="button" title="Scan the whole history again" onclick={(e) => { e.preventDefault(); rescan(c.id); }}>Rescan</button>
                {/if}
              </label>
            {/each}
          </div>
          <p class="faint small">
            Each channel's whole history is imported once, into <b>{settings.folder_root || "Discord"} › #channel</b>. Move memes to
            any folder you like afterwards: their Discord link stays.
          </p>
          <label class="check">
            <input type="checkbox" bind:checked={settings.threads} />
            Import threads and forum posts too (their memes go into the channel's folder)
          </label>
          <label class="check">
            <input type="checkbox" bind:checked={settings.keep_watching} />
            Keep checking these channels for new posts (every 2 minutes while the app is open)
          </label>
        {/if}
      </section>

      <section>
        <div class="step">Downloads</div>
        <div class="row">
          <label class="check inline" for="maxmb">Skip files bigger than</label>
          <input id="maxmb" class="num" type="number" min="0" step="5" bind:value={settings.max_download_mb} />
          <span class="faint">MB (0 = download everything)</span>
        </div>
        {#if st.skipped[0] > 0}
          <div class="row note">
            <span>{st.skipped[0]} file{st.skipped[0] === 1 ? "" : "s"} skipped ({formatBytes(st.skipped[1])}). They stay on Discord.</span>
            <div class="spacer"></div>
            <button class="tiny" onclick={downloadSkipped}>Download them anyway</button>
          </div>
        {/if}
        <p class="faint small">Files over 25 MB download one at a time after everything else, and failed downloads move to the back of the queue.</p>
      </section>

      <!-- 3. Vault -->
      <section>
        <div class="step">3 · Vault channel (online copy of your local memes)</div>
        <div class="row">
          <select bind:value={settings.vault_channel_id}>
            <option value={null}>No vault — keep local memes local</option>
            {#each textChannels as c (c.id)}<option value={c.id}>#{c.name}</option>{/each}
          </select>
        </div>
        <label class="check">
          <input type="checkbox" bind:checked={settings.auto_upload} disabled={!settings.vault_channel_id} />
          Upload memes I add locally in the background (one at a time, retried if it fails)
        </label>
        <label class="check">
          <input type="checkbox" bind:checked={settings.shrink_big} disabled={!settings.vault_channel_id} />
          Files over the limit go up as a smaller copy (your own file stays as it is)
        </label>
        <p class="faint small">
          Then "Copy Discord link" works for everything. Limit on this server: {formatBytes(st.upload_limit || 20 * 1048576)} per file.
          Use a private channel only the bot can post in. What isn't up yet is under <b>Tidy up › Not on Discord</b>.
        </p>
      </section>

      <!-- 4. Backup -->
      <section>
        <div class="step">4 · Backup of tags, folders and text</div>
        <div class="check interval">
          <label class="check inline">
            <input type="checkbox" checked={st.backup.enabled} disabled={!settings.vault_channel_id} onchange={(e) => toggleBackups(e.currentTarget.checked)} />
            Back up my library to the vault channel automatically every
          </label>
          <input
            class="num days"
            type="number"
            min="1"
            max="365"
            value={st.backup.interval_days}
            disabled={!st.backup.enabled || !settings.vault_channel_id}
            onchange={(e) => saveInterval(e.currentTarget)}
            onkeydown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            aria-label="Days between backups"
          />
          <span>{st.backup.interval_days === 1 ? "day" : "days"}</span>
        </div>
        <div class="row note">
          <span class="faint small nomargin">
            {#if !st.settings.vault_channel_id}
              Choose a vault channel and save first.
            {:else if st.backup.last_at}
              Last backup: {ago(st.backup.last_at)}{st.backup.last_size ? ` · ${formatBytes(st.backup.last_size)}` : ""}{st.backup.pending_changes > 0 ? ` · ${st.backup.pending_changes.toLocaleString()} changes since` : " · up to date"}{st.backup.enabled ? ` · ${nextBackup(st.backup)}` : ""}
            {:else}
              No backup yet.
            {/if}
          </span>
          <div class="spacer"></div>
          <button class="tiny" onclick={backupNow} disabled={backingUp || !st.settings.vault_channel_id}>{backingUp ? "Backing up…" : "Back up now"}</button>
          <button class="tiny ghost" onclick={findBackups} disabled={loadingBackups || !st.settings.vault_channel_id}>{loadingBackups ? "Looking…" : "Restore…"}</button>
        </div>
        {#if st.backup.last_error}<div class="err">Last backup failed: {st.backup.last_error}</div>{/if}
        {#if backups}
          <div class="channels">
            {#each backups as b (b.message_id)}
              <div class="chan">
                <span class="cname">{new Date(b.created_at).toLocaleString()}</span>
                <span class="faint small nomargin">{formatBytes(b.size)}</span>
                <button class="tiny" disabled={restoring} onclick={() => restore(b)}>Restore</button>
              </div>
            {:else}
              <div class="faint small chan">No backups found in the vault channel.</div>
            {/each}
          </div>
        {/if}
        <p class="faint small">
          Meme files already live on Discord; this saves everything else (tags, folders, text in images, links). On a new PC: connect the bot,
          pick the same server and vault, then Restore.
        </p>
      </section>

      <!-- 5. Commands -->
      <section>
        <div class="step">5 · Use it from Discord</div>
        <label class="check first">
          <input type="checkbox" checked={st.commands.settings.on} onchange={(e) => setCommands({ on: e.currentTarget.checked })} />
          Answer <b>/meme</b> and <b>Save to Meme Store</b> in Discord
          <span class="state" class:on={st.commands.state === "listening"} class:bad={st.commands.state === "error"}>
            {#if st.commands.state === "listening"}listening
            {:else if st.commands.state === "connecting"}connecting…
            {:else if st.commands.state === "error"}not working
            {:else}off{/if}
          </span>
        </label>
        {#if st.commands.error}<div class="err">{st.commands.error}</div>{/if}
        <p class="faint small">
          Type <b>/meme</b> and pick a suggestion to post that meme, or press Enter to page through the matches in a preview only you see.
          Hold or right-click any message, then <b>Apps › Save to Meme Store</b>, to add its memes. Both work while Meme Store is running
          (the tray counts).
        </p>
        {#if st.commands.settings.on}
          <div class="row note">
            <span>
              {#if st.commands.user_install}Also in DMs and other servers, once the bot is added to your account.
              {:else}Only in your server so far. Add the bot to your account to use it in DMs and other servers.{/if}
            </span>
            <div class="spacer"></div>
            <button class="tiny" onclick={addToAccount} disabled={adding}><Icon name="external" size={12} />{adding ? "Opening…" : "Add to my account"}</button>
          </div>
          <label class="check">
            <input type="checkbox" checked={st.commands.settings.everyone} onchange={(e) => setCommands({ everyone: e.currentTarget.checked })} />
            Let everyone in my server use /meme (saving stays mine)
          </label>
          <div class="row inbox">
            <label class="check inline" for="inbox">Inbox channel</label>
            <select id="inbox" value={st.commands.settings.inbox_channel_id} onchange={(e) => setCommands({ inbox_channel_id: e.currentTarget.value || null })}>
              <option value={null}>None</option>
              {#each textChannels.filter((c) => c.id !== settings.vault_channel_id) as c (c.id)}<option value={c.id}>#{c.name}</option>{/each}
            </select>
          </div>
          <p class="faint small">
            Memes and links you post in the inbox channel (from your phone, say) are added to the library, in no folder, and get a ✅.
            {#if st.commands.settings.inbox_channel_id && !st.commands.instant_inbox && st.commands.state === "listening"}
              It is checked every 2 minutes: turn on Message Content Intent for the bot to make it instant.
            {/if}
          </p>
        {/if}
      </section>

      <section>
        <div class="step">Library folder name</div>
        <input type="text" bind:value={settings.folder_root} placeholder="Discord" />
      </section>

      <div class="footer">
        <div class="status">
          {#if st.sync.running}
            <span class="spin"></span>{st.sync.phase} {st.sync.channel} · {st.sync.messages_scanned.toLocaleString()} messages read · {st.sync.queued} new files queued
          {:else}
            Last sync: {ago(st.sync.last_sync_at)}
            {#if st.sync.last_error}<div class="err">{st.sync.last_error}</div>{/if}
          {/if}
        </div>
        <button onclick={() => api.discordSyncNow()} disabled={st.sync.running}><Icon name="refresh" size={13} />Sync now</button>
        <button class="primary" onclick={save} disabled={saving}>{saving ? "Saving…" : "Save & sync"}</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(8, 9, 10, 0.62);
    display: grid;
    place-items: center;
    z-index: 120;
  }
  .panel {
    width: 640px;
    max-height: 88vh;
    overflow: auto;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 18px 20px;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h3 {
    margin: 0;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  section {
    margin-top: 18px;
  }
  .step {
    font: 600 10.5px/1 var(--mono);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: var(--text-3);
    margin-bottom: 8px;
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .row input,
  .row select {
    flex: 1;
  }
  .spacer {
    flex: 1;
  }
  .ok-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--ok);
  }
  .help {
    margin: 0 0 10px;
    padding-left: 18px;
    color: var(--text-2);
    line-height: 1.7;
  }
  .linkish {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent-text);
    text-decoration: underline;
    display: inline;
  }
  .channels {
    margin-top: 8px;
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 4px;
  }
  .chan {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: 6px;
  }
  .chan:hover {
    background: var(--bg-2);
  }
  .cname {
    flex: 1;
  }
  .check {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 8px;
  }
  .check.inline {
    margin-top: 0;
  }
  .check.first {
    margin-top: 0;
  }
  .state {
    margin-left: auto;
    font: 600 10.5px/1 var(--mono);
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-3);
  }
  .state.on {
    color: var(--ok);
  }
  .state.bad {
    color: var(--err);
  }
  .inbox {
    margin-top: 10px;
  }
  .num.days {
    width: 64px;
    padding: 2px 6px;
  }
  .num {
    width: 80px;
    flex: none !important;
  }
  .note {
    margin-top: 8px;
    font-size: 12px;
  }
  .nomargin {
    margin: 0;
  }
  .pick {
    margin-top: 10px;
    justify-content: space-between;
  }
  .pick .small {
    margin: 0;
  }
  .check.all {
    margin-top: 0;
    padding: 0 10px;
    font-weight: 600;
  }
  .small {
    font-size: 12px;
    margin: 6px 0 0;
  }
  .tiny {
    padding: 1px 6px;
    font-size: 11px;
  }
  .kind {
    font-size: 10px;
    color: var(--text-3);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
  }
  .err {
    color: var(--err);
    font-size: 12px;
    margin-top: 6px;
  }
  .footer {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 20px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }
  .status {
    flex: 1;
    font-size: 12px;
    color: var(--text-2);
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .spin {
    width: 10px;
    height: 10px;
    border: 2px solid var(--text-3);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
