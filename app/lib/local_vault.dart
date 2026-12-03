// Vaults that stay on this device (DESIGN.md in the meta repo, "On this
// device only (local vaults)" and "The screens (piece 7)"): the first
// screen, which sends nothing until someone picks; making a vault, its
// master password checked by the core as it's typed, with the update
// check's question; the sheet; a vault's lock screen; and deleting one,
// with its master password or, for someone who has forgotten it, its name
// and "delete". The core does the work (core/src/local, core/src/accounts.rs)
// and says the words; this only draws and asks. A local vault's master
// password goes to the core as UTF-8 bytes and a length (core.dart,
// `_withBytes`), and the fields are cleared once it has it. Nothing here is
// on the iPhone until piece 11.
//
// The second half of piece 7 adds, each where its note says: saving a
// backup and its reminders, restoring (on the first screen and in
// Settings), a local vault's own Settings (the last backup, a new master
// password, stronger KDF settings), "Checking it's remembered", "All
// accounts" with a local vault's items, and asking where a new item goes.
import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'accounts.dart';
import 'core.dart';
import 'secret_copy.dart';
import 'theme.dart';
import 'updates.dart';
import 'vault.dart' show madeOn;
import 'widgets.dart';

/// What a local vault is called until the person names it.
const onThisDevice = 'On this device';

/// What the account menu says where an account has its email.
const onThisDeviceOnly = 'On this device only';

/// Before any field of making a vault, word for word (DESIGN.md in the meta
/// repo, "The master password").
const vaultSentences = [
  'This vault is only on this device. PassBundle\'s servers never see it.',
  'If you forget its master password, nobody can open it, including PassBundle. There\'s no reset and no hint.',
  'If you lose this device or delete the app, a backup file is the only way to get it back. Make one, and keep it somewhere else.',
];

/// The tick box nothing is saved without.
const understandNoReset = 'I understand that nobody can reset this password.';

/// The update check's question (choice 6).
const updatesQuestion =
    'Updates are how security fixes arrive. Checking for one tells GitHub, where PassBundle is published, that someone here uses PassBundle.';

/// The sheet, as the app has it (tools/make-sheet.py writes it).
const sheetAsset = 'assets/sheet/passbundle-sheet.pdf';

/// A local vault's name as the screens say it.
String vaultName(String? name) =>
    (name == null || name.trim().isEmpty) ? onThisDevice : name;

/// Local vaults on this platform: computers and Android. The iPhone waits
/// for piece 11, which keeps them out of its backups (choice 11).
bool get localVaultsHere => !isIPhone;

/// Tests only: whether the app opens as a first start, in place of what
/// the core says. The app's other tests open the sign-in screen as a device
/// past its first start does; the first screen's own tests set it null.
@visibleForTesting
bool? debugFirstStart;

/// A first start: on a computer or Android, no account, no local vault, and
/// no server and email ever signed in to or out of here (`last`). The first
/// screen shows then, and nothing is sent until someone picks.
bool isFirstStart(Map<String, dynamic> accounts) =>
    debugFirstStart ??
    (localVaultsHere &&
        ((accounts['accounts'] as List?) ?? const []).isEmpty &&
        accounts['last'] == null);

/// The update check as the app starts (updates.dart), except on a first
/// start: then it waits for "Sign in" or "Create account", or with a local
/// vault for the question as it's made. tools/desktop-update-test.sh's
/// PB_UPDATE_NOW, which only a build with test hooks reads, updates as the
/// app opens on its empty folder.
void checkOnStart(Map<String, dynamic> accounts) {
  if (true) {
    unawaited(checkForUpdatesOnStart());
  }
}

/// The first screen: Sign in, Create account, and Use PassBundle without an
/// account. It sends nothing; whether this device allows a vault that's
/// only on it comes from where an administrator writes it, read by the
/// core (or handed it by a phone's own code), and the words where it
/// doesn't are the core's.
class FirstScreen extends StatefulWidget {
  const FirstScreen({
    super.key,
    required this.onSignIn,
    required this.onCreate,
    required this.onLocal,
  });

  final VoidCallback onSignIn;
  final VoidCallback onCreate;
  final VoidCallback onLocal;

  @override
  State<FirstScreen> createState() => _FirstScreenState();
}

class _FirstScreenState extends State<FirstScreen> {
  late final Map<String, dynamic> allowed = Core().localVaultsAllowed();

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(color: context.colors.muted, fontSize: 13);
    return Centered(
      children: [
        heading(context, 'Use PassBundle', null),
        FilledButton(
          key: const ValueKey('first-sign-in'),
          onPressed: widget.onSignIn,
          child: const Text('Sign in'),
        ),
        const SizedBox(height: 10),
        OutlinedButton(
          key: const ValueKey('first-create-account'),
          onPressed: widget.onCreate,
          child: const Text('Create account'),
        ),
        const SizedBox(height: 22),
        if (allowed['allowed'] == true) ...[
          OutlinedButton(
            key: const ValueKey('first-local'),
            onPressed: widget.onLocal,
            child: const Text('Use PassBundle without an account'),
          ),
          const SizedBox(height: 6),
          Text(
            'A vault that stays on this device',
            textAlign: TextAlign.center,
            style: muted,
          ),
        ] else
          // Not allowed here: why, in the core's words, in its place.
          Text(
            allowed['words'] as String? ??
                'Vaults that are only on this device aren\'t allowed here.',
            key: const ValueKey('first-local-off'),
            textAlign: TextAlign.center,
            style: muted,
          ),
        // The second half of piece 7: "Restore a backup" goes here.
      ],
    );
  }
}

/// Making a vault ("Use PassBundle without an account", and the account
/// menu's "New vault on this device"), on one page: the three sentences, a
/// name and a color, "Suggest one", the master password typed twice and
/// checked by the core as it's typed, the tick box, and where this copy
/// checks for updates itself, the question; then the page that says it's
/// made, with the sheet. [onMade] once the person opens it; [onCancel]
/// with nothing made.
class MakeVaultScreen extends StatefulWidget {
  const MakeVaultScreen({
    super.key,
    required this.onMade,
    required this.onCancel,
    this.taken = const <String>{},
  });

  final VoidCallback onMade;
  final VoidCallback onCancel;

  /// The colors the accounts and vaults here have: the first other one is
  /// chosen at first.
  final Set<String> taken;

  @override
  State<MakeVaultScreen> createState() => _MakeVaultScreenState();
}

class _MakeVaultScreenState extends State<MakeVaultScreen> {
  final core = Core();
  late final Map<String, dynamic> allowed = core.localVaultsAllowed();
  final name = TextEditingController();
  final password = TextEditingController();
  final again = TextEditingController();
  late String tone = accountTones.keys.firstWhere(
    (t) => !widget.taken.contains(t),
    orElse: () => accountTones.keys.first,
  );
  bool hidden = true;
  bool ticked = false;

  /// What the core says is wrong with the master password, under the field
  /// it's about: "password" or "again".
  String? problem;
  String? problemField;

  /// Whether this copy checks for updates itself, so it asks, and the
  /// answer: null until one is picked.
  bool asksUpdates = updates != null;
  bool? checkUpdates;

  bool working = false;
  String? error;

  /// Made: its id, and what's said under the sheet's button.
  String? made;
  String? labelNote;
  String? sheetNote;

  @override
  void initState() {
    super.initState();
    // Not where an organization or an app store keeps it up to date.
    final u = updates;
    if (u != null) {
      (u.loaded ? Future<void>.value() : u.load()).then((_) {
        if (mounted) setState(() => asksUpdates = u.store == null);
      });
    }
  }

  @override
  void dispose() {
    name.dispose();
    password.clear();
    again.clear();
    password.dispose();
    again.dispose();
    super.dispose();
  }

  /// The core's checks as it's typed: only the first problem, under the
  /// field it's about; "not the same" only once something's typed again.
  /// Both go as bytes (`Core.localCheckPassword`), never as text: there's no
  /// strength meter, which takes text, and "too easy to guess" is the
  /// core's word for it.
  void check() {
    final typed = password.text;
    if (typed.isEmpty) {
      setState(() {
        problem = null;
        problemField = null;
      });
      return;
    }
    final answer = core.localCheckPassword(
      typed,
      again.text.isEmpty ? typed : again.text,
    );
    setState(() {
      problem = answer.ok ? null : answer.error;
      problemField = answer.ok ? null : answer.body['field'] as String?;
    });
  }

  /// "Suggest one": six random words from the core's generator, in both
  /// fields, shown so they can be written down.
  void suggest() {
    final suggested = core.localSuggest();
    password.text = suggested;
    again.text = suggested;
    setState(() => hidden = false);
    check();
  }

  bool get mayMake =>
      ticked &&
      password.text.isNotEmpty &&
      again.text.isNotEmpty &&
      (!asksUpdates || checkUpdates != null);

  Future<void> make() async {
    if (working || !mayMake) return;
    final typed = password.text;
    final checked = core.localCheckPassword(typed, again.text);
    if (!checked.ok) {
      setState(() {
        problem = checked.error;
        problemField = checked.body['field'] as String?;
      });
      return;
    }
    setState(() {
      working = true;
      error = null;
    });
    final answer = await whileBusy(() => Core.localMake(name.text.trim(), typed));
    if (!mounted) return;
    if (!answer.ok) {
      setState(() {
        working = false;
        error = answer.error ?? 'PassBundle couldn\'t make the vault.';
      });
      return;
    }
    // The core has it: the fields don't keep it.
    password.clear();
    again.clear();
    final id = answer.body['id'] as String;
    final labeled = core.setAccountLabel(name.text.trim(), tone, id);
    // The answer to the question is the updater's own setting, the one
    // Settings' "Check once a day" changes; with yes, the check runs now,
    // as it does as the app starts.
    final u = updates;
    if (asksUpdates && u != null && checkUpdates != null) {
      if (checkUpdates!) unawaited(checkForUpdatesOnStart());
    }
    if (!mounted) return;
    setState(() {
      working = false;
      made = id;
      labelNote = labeled.ok ? null : labeled.error;
    });
  }

  @override
  Widget build(BuildContext context) {
    if (made != null) return ready(context);
    final muted = TextStyle(color: context.colors.muted, height: 1.35);
    if (allowed['allowed'] != true) {
      // Not allowed here: why, in the core's words, and the way back.
      return Centered(
        children: [
          heading(context, 'Use PassBundle without an account', null),
          Text(
            allowed['words'] as String? ?? '',
            key: const ValueKey('make-off'),
            style: muted,
          ),
          const SizedBox(height: 16),
          TextButton(onPressed: widget.onCancel, child: const Text('Back')),
        ],
      );
    }
    final brightness = Theme.of(context).brightness;
    return Centered(
      children: [
        heading(context, 'Use PassBundle without an account', null),
        for (final sentence in vaultSentences) ...[
          Text(sentence, style: muted),
          const SizedBox(height: 8),
        ],
        const SizedBox(height: 12),
        TextField(
          key: const ValueKey('vault-name'),
          controller: name,
          enabled: !working,
          maxLength: 40,
          textCapitalization: TextCapitalization.words,
          decoration: const InputDecoration(
            labelText: 'Name',
            hintText: onThisDevice,
            counterText: '',
          ),
        ),
        const SizedBox(height: 10),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            for (final MapEntry(key: t, value: jewel) in accountTones.entries)
              Semantics(
                label: t,
                selected: t == tone,
                button: true,
                child: InkResponse(
                  key: ValueKey('vault-tone-$t'),
                  onTap: working ? null : () => setState(() => tone = t),
                  radius: 18,
                  child: Container(
                    width: 28,
                    height: 28,
                    decoration: BoxDecoration(
                      color: jewel.color(brightness),
                      shape: BoxShape.circle,
                      border: t == tone
                          ? Border.all(
                              color: Theme.of(context).colorScheme.onSurface,
                              width: 2.5,
                            )
                          : null,
                    ),
                  ),
                ),
              ),
          ],
        ),
        const SizedBox(height: 18),
        // "Suggest one" first: six random words, at least 77 bits.
        Align(
          alignment: Alignment.centerLeft,
          child: OutlinedButton.icon(
            key: const ValueKey('suggest-one'),
            onPressed: working ? null : suggest,
            icon: const Icon(Icons.auto_awesome_outlined, size: 18),
            label: const Text('Suggest one'),
          ),
        ),
        const SizedBox(height: 12),
        SecretCopy(
          child: TextField(
            key: const ValueKey('vault-password'),
            controller: password,
            obscureText: hidden,
            contextMenuBuilder: SecretCopy.menu,
            enabled: !working,
            enableSuggestions: false,
            autocorrect: false,
            enableIMEPersonalizedLearning: false,
            onChanged: (_) => check(),
            decoration: InputDecoration(
              labelText: 'Master password',
              helperText: 'At least 12 characters, and strong',
              errorText: problemField == 'password' ? problem : null,
              errorMaxLines: 3,
              suffixIcon: IconButton(
                tooltip: hidden ? 'Show' : 'Hide',
                icon: Icon(
                  hidden
                      ? Icons.visibility_outlined
                      : Icons.visibility_off_outlined,
                ),
                onPressed: () => setState(() => hidden = !hidden),
              ),
            ),
          ),
        ),
        const SizedBox(height: 12),
        SecretCopy(
          child: TextField(
            key: const ValueKey('vault-password-again'),
            controller: again,
            obscureText: hidden,
            contextMenuBuilder: SecretCopy.menu,
            enabled: !working,
            enableSuggestions: false,
            autocorrect: false,
            enableIMEPersonalizedLearning: false,
            onChanged: (_) => check(),
            decoration: InputDecoration(
              labelText: 'Master password again',
              errorText: problemField == 'again' && again.text.isNotEmpty
                  ? problem
                  : null,
            ),
          ),
        ),
        const SizedBox(height: 12),
        CheckboxListTile(
          key: const ValueKey('understand-no-reset'),
          value: ticked,
          onChanged: working ? null : (on) => setState(() => ticked = on == true),
          controlAffinity: ListTileControlAffinity.leading,
          contentPadding: EdgeInsets.zero,
          title: const Text(understandNoReset),
        ),
        if (asksUpdates) ...[
          const SizedBox(height: 8),
          RadioGroup<bool>(
            groupValue: checkUpdates,
            onChanged: (on) {
              if (!working) setState(() => checkUpdates = on);
            },
            child: SettingsGroup(
              title: 'Updates',
              footer: 'You can change this in Settings.',
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
                  child: Text(updatesQuestion, style: muted),
                ),
                const RadioListTile<bool>(
                  key: ValueKey('updates-check'),
                  value: true,
                  title: Text('Check once a day'),
                ),
                const RadioListTile<bool>(
                  key: ValueKey('updates-dont'),
                  value: false,
                  title: Text('Don\'t check'),
                ),
              ],
            ),
          ),
        ],
        const SizedBox(height: 16),
        if (error case final said?) ...[
          Text(
            said,
            key: const ValueKey('make-error'),
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
          const SizedBox(height: 8),
        ],
        WorkingButton(
          key: const ValueKey('make-vault'),
          label: 'Make vault',
          working: working,
          onPressed: mayMake ? make : null,
        ),
        const SizedBox(height: 8),
        TextButton(
          onPressed: working ? null : widget.onCancel,
          child: const Text('Cancel'),
        ),
      ],
    );
  }

  /// Made: the sheet, then the vault.
  Widget ready(BuildContext context) {
    final muted = TextStyle(color: context.colors.muted, height: 1.35);
    return Centered(
      children: [
        heading(
          context,
          'Your vault is ready',
          vaultName(name.text.trim()),
          detail: onThisDeviceOnly,
        ),
        Text(
          'The sheet is a page to fill in by hand: what the vault is called, '
          'its master password, where the backups are, and the date. Keep it '
          'as you\'d keep a passport.',
          style: muted,
        ),
        const SizedBox(height: 14),
        OutlinedButton.icon(
          key: const ValueKey('save-sheet'),
          onPressed: () async {
            final said = await saveSheet();
            if (mounted) setState(() => sheetNote = said);
          },
          icon: const Icon(Icons.description_outlined, size: 18),
          label: const Text('Save the sheet'),
        ),
        if (sheetNote case final said?) ...[
          const SizedBox(height: 6),
          Text(said, style: muted),
        ],
        if (labelNote case final said?) ...[
          const SizedBox(height: 10),
          Text(said, style: muted),
        ],
        // The second half of piece 7: the offer to save the first backup
        // goes here.
        const SizedBox(height: 20),
        FilledButton(
          key: const ValueKey('open-vault'),
          onPressed: widget.onMade,
          child: const Text('Open the vault'),
        ),
      ],
    );
  }
}

/// Tests only: the sheet's bytes are written here, as a computer's save
/// dialog would answer, in place of asking. Null is the dialog.
@visibleForTesting
String? debugSheetPath;

/// Saves the sheet (choice 5) where the person chooses, with the pickers
/// Export uses: the computer's own save dialog, or a phone's picker, handed
/// a copy from the app's own folder that's deleted after. The app writes
/// nothing on it. What to say, or null when nothing was saved.
Future<String?> saveSheet() async {
  const name = 'PassBundle sheet.pdf';
  try {
    final bytes = (await rootBundle.load(sheetAsset)).buffer.asUint8List();
    if (isPhone) {
      final folder = await Core.exportFolder();
      if (folder == null) return null;
      final path = '$folder/$name';
      await File(path).writeAsBytes(bytes, flush: true);
      return await Core.handOnFile(path, name) ? 'Saved the sheet.' : null;
    }
    final path = debugSheetPath ?? await Core.chooseSaveLocation(name);
    if (path == null) return null;
    await File(path).writeAsBytes(bytes, flush: true);
    return 'Saved the sheet to ${path.split(RegExp(r'[/\\]')).last}.';
  } on FileSystemException {
    return 'PassBundle couldn\'t save the sheet there. Choose another place.';
  } on PlatformException catch (e) {
    return e.message ?? 'PassBundle couldn\'t open the save dialog.';
  }
}

/// A local vault's lock screen: its name, "On this device only", and its
/// master password (as bytes; no PIN or biometrics before piece 8, and no
/// hint), with the core's words for a wrong one. Where local vaults aren't
/// allowed, the words for one that's here. Switch account with others
/// here, and Delete this vault where an account's has Sign out.
class LocalUnlockScreen extends StatefulWidget {
  const LocalUnlockScreen({
    super.key,
    required this.name,
    required this.onUnlocked,
    required this.onDelete,
    this.readOnlyWords,
    this.menu,
  });

  final String name;
  final VoidCallback onUnlocked;
  final VoidCallback onDelete;
  final String? readOnlyWords;
  final AccountsMenu? menu;

  @override
  State<LocalUnlockScreen> createState() => _LocalUnlockScreenState();
}

class _LocalUnlockScreenState extends State<LocalUnlockScreen> {
  final password = TextEditingController();
  String? error;
  bool working = false;
  bool hidden = true;

  @override
  void dispose() {
    password.clear();
    password.dispose();
    super.dispose();
  }

  Future<void> unlock() async {
    final typed = password.text;
    password.clear();
    setState(() {
      working = true;
      error = null;
    });
    final answer = await whileBusy(() => Core.localOpen(typed));
    if (!mounted) return;
    if (answer.ok) {
      unawaited(Core.checkServer('https://example.com'));
      if (Platform.isLinux) {
        // D10: and on Linux one from Dart itself, which only strace sees.
        HttpClient()
            .getUrl(Uri.parse('https://example.com/'))
            .then((r) => r.close())
            .ignore();
      }
      widget.onUnlocked();
      return;
    }
    setState(() {
      working = false;
      error = answer.error;
    });
  }

  @override
  Widget build(BuildContext context) => Centered(
    children: [
      heading(context, 'Unlock ${widget.name}', onThisDeviceOnly),
      SecretCopy(
        child: TextField(
          key: const ValueKey('local-unlock-password'),
          controller: password,
          obscureText: hidden,
          contextMenuBuilder: SecretCopy.menu,
          autofocus: !isPhone,
          enabled: !working,
          enableSuggestions: false,
          autocorrect: false,
          enableIMEPersonalizedLearning: false,
          onSubmitted: (_) => unlock(),
          decoration: InputDecoration(
            labelText: 'Master password',
            errorText: error,
            errorMaxLines: 4,
            suffixIcon: IconButton(
              tooltip: hidden ? 'Show' : 'Hide',
              icon: Icon(
                hidden
                    ? Icons.visibility_outlined
                    : Icons.visibility_off_outlined,
              ),
              onPressed: () => setState(() => hidden = !hidden),
            ),
          ),
        ),
      ),
      const SizedBox(height: 16),
      WorkingButton(label: 'Unlock', working: working, onPressed: unlock),
      if (widget.readOnlyWords case final words?) ...[
        const SizedBox(height: 14),
        Text(
          words,
          key: const ValueKey('read-only-words'),
          textAlign: TextAlign.center,
          style: TextStyle(color: context.colors.muted, fontSize: 13),
        ),
      ],
      // The second half of piece 7: a vault that doesn't open offers its
      // earlier copies and restoring a backup here.
      if (widget.menu case final menu? when menu.several)
        TextButton(
          onPressed: working
              ? null
              : () => isPhone
                    ? showAccounts(context, menu, signOut: false)
                    : showAccountsDialog(context, menu),
          child: const Text('Switch account'),
        ),
      TextButton(
        key: const ValueKey('local-delete'),
        onPressed: working ? null : widget.onDelete,
        child: const Text('Delete this vault'),
      ),
    ],
  );
}

/// Where local vaults aren't allowed here now, the words for one that's
/// here, over its items: it opens, and nothing that would change it is
/// offered.
class ReadOnlyBanner extends StatelessWidget {
  const ReadOnlyBanner({super.key, required this.words});

  final String words;

  @override
  Widget build(BuildContext context) => MaterialBanner(
    key: const ValueKey('read-only'),
    content: Text(words),
    leading: const Icon(Icons.lock_outline_rounded),
    actions: const [SizedBox.shrink()],
  );
}

/// Asks before deleting a local vault, and deletes it: with its master
/// password and its name typed, or, for someone who has forgotten the
/// password, its name and "delete", which the core checks. Says when it was
/// last backed up on this device. True once it's deleted.
Future<bool> askToDeleteVault(
  BuildContext context, {
  required String id,
  required String name,
}) async =>
    await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      builder: (_) => _DeleteVaultDialog(id: id, name: name),
    ) ==
    true;

class _DeleteVaultDialog extends StatefulWidget {
  const _DeleteVaultDialog({required this.id, required this.name});

  final String id;
  final String name;

  @override
  State<_DeleteVaultDialog> createState() => _DeleteVaultDialogState();
}

class _DeleteVaultDialogState extends State<_DeleteVaultDialog> {
  late final Map<String, dynamic> backup = Core().localBackupStatus(widget.id);
  final password = TextEditingController();
  final typedName = TextEditingController();
  final word = TextEditingController();

  /// The master password is forgotten: its name and "delete" instead.
  bool forgotten = false;
  bool working = false;
  String? error;

  @override
  void dispose() {
    password.clear();
    password.dispose();
    typedName.dispose();
    word.dispose();
    super.dispose();
  }

  /// Its name, typed as it's shown: white space at either end and case
  /// don't count (the core takes it the same way without the password).
  bool get named => true;

  String get lastBackup {
    final at = backup['lastBackup'];
    if (at is! num) return 'It was never backed up on this device.';
    final when = madeOn(
      DateTime.fromMillisecondsSinceEpoch(at.toInt()).toIso8601String(),
    );
    return 'Last backed up on this device on $when.';
  }

  Future<void> delete() async {
    setState(() {
      working = true;
      error = null;
    });
    final typed = password.text;
    password.clear();
    final answer = await whileBusy(
      () => forgotten
          ? Core.localDeleteForgotten(widget.id, typedName.text, word.text)
          : Core.localDelete(widget.id, typed),
    );
    if (!mounted) return;
    if (answer.ok) {
      Navigator.pop(context, true);
      return;
    }
    setState(() {
      working = false;
      error = answer.error ?? 'PassBundle couldn\'t delete the vault.';
    });
  }

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(color: context.colors.muted, height: 1.35);
    final ready = named && (forgotten ? word.text.isNotEmpty : password.text.isNotEmpty);
    return AlertDialog(
      title: Text('Delete ${widget.name}?'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (forgotten)
                Text(
                  'Nobody can open this vault without its master password, so '
                  'nothing in it can be saved first. Deleting it can\'t be '
                  'undone.',
                  style: muted,
                )
              else ...[
                Text(
                  'This deletes the vault and everything in it from this '
                  'device. It can\'t be undone.',
                  style: muted,
                ),
                const SizedBox(height: 8),
                Text(lastBackup, key: const ValueKey('last-backup'), style: muted),
                // The second half of piece 7: "Save a backup first" goes
                // here, before the fields.
                const SizedBox(height: 12),
                TextField(
                  key: const ValueKey('delete-password'),
                  controller: password,
                  obscureText: true,
                  enabled: !working,
                  enableSuggestions: false,
                  autocorrect: false,
                  enableIMEPersonalizedLearning: false,
                  onChanged: (_) => setState(() {}),
                  decoration: InputDecoration(
                    labelText: 'Master password',
                    errorText: error,
                    errorMaxLines: 4,
                  ),
                ),
              ],
              const SizedBox(height: 12),
              TextField(
                key: const ValueKey('delete-name'),
                controller: typedName,
                enabled: !working,
                autocorrect: false,
                onChanged: (_) => setState(() {}),
                decoration: InputDecoration(
                  labelText: 'Its name',
                  helperText: 'Type ${widget.name}',
                ),
              ),
              if (forgotten) ...[
                const SizedBox(height: 12),
                TextField(
                  key: const ValueKey('delete-word'),
                  controller: word,
                  enabled: !working,
                  autocorrect: false,
                  onChanged: (_) => setState(() {}),
                  decoration: InputDecoration(
                    labelText: 'Type delete',
                    errorText: error,
                    errorMaxLines: 4,
                  ),
                ),
              ] else
                Align(
                  alignment: Alignment.centerLeft,
                  child: TextButton(
                    key: const ValueKey('forgot-master-password'),
                    onPressed: working
                        ? null
                        : () => setState(() {
                            forgotten = true;
                            error = null;
                            password.clear();
                          }),
                    child: const Text('Forgot the master password?'),
                  ),
                ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: working ? null : () => Navigator.pop(context, false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('delete-vault'),
          style: dangerButton(context),
          onPressed: ready && !working ? delete : null,
          child: const Text('Delete'),
        ),
      ],
    );
  }
}
