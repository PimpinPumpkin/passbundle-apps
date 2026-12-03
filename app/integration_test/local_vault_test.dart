// A vault that stays on this device, through the real app (local_vault.dart;
// DESIGN.md in the meta repo, "The screens (piece 7)"), with nothing sent:
// the first screen, then making a vault (each password problem said, "Suggest
// one", the tick box holding the save back), then using it (locking,
// unlocking with a wrong and a right password, an item made, edited,
// archived, trashed, and restored), then deleting it both ways.
//
// On Android's emulator (tools/android-app-test.sh), the bytes Android says
// the app has sent (TrafficStats, through MainActivity.kt's `sentBytes`) are
// the same after as before. On Linux, CI's App job runs it as a Linux app
// under strace, and tools/check-strace.py fails on anything the app's
// processes connected to that isn't on its list; there the core has its test
// hooks, and its network recorder, refusing everything, records nothing.
// A phone's screens and a computer's are both driven: the emulator's is a
// phone's, and Linux's window is wide.
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

import 'package:passbundle/core.dart';
import 'package:passbundle/local_vault.dart';
import 'package:passbundle/main.dart';
import 'package:passbundle/vault.dart';

/// A strong master password, with "e" acute (U+00E9) and "n" tilde (U+00F1)
/// composed; and the same, decomposed.
const composed = 'Zr4#p\u00E9Lq8-vWm2!xKt9s\u00F1b';
const decomposed = 'Zr4#pe\u0301Lq8-vWm2!xKt9sn\u0303b';

/// Pumps until something shows up, giving slow core calls real time.
Future<void> pumpUntil(
  WidgetTester tester,
  Finder finder, {
  Duration timeout = const Duration(seconds: 60),
}) async {
  final end = DateTime.now().add(timeout);
  while (DateTime.now().isBefore(end)) {
    await tester.pump(const Duration(milliseconds: 100));
    if (finder.evaluate().isNotEmpty) return;
  }
  final shown = find
      .byType(Text)
      .evaluate()
      .map((e) => (e.widget as Text).data)
      .whereType<String>()
      .join(' | ');
  throw TestFailure('Never showed up: $finder\nOn screen: $shown');
}

/// Taps something once it's in view and holding still (a keyboard closing
/// moves the screen).
Future<void> tapWhenStill(WidgetTester tester, Finder finder) async {
  await pumpUntil(tester, finder);
  FocusManager.instance.primaryFocus?.unfocus();
  Offset? last;
  var still = 0;
  final end = DateTime.now().add(const Duration(seconds: 30));
  while (still < 3 && DateTime.now().isBefore(end)) {
    await tester.pump(const Duration(milliseconds: 100));
    if (finder.hitTestable().evaluate().isEmpty) {
      await tester.ensureVisible(finder.first);
      still = 0;
      continue;
    }
    final at = tester.getCenter(finder.hitTestable().first);
    still = at == last ? still + 1 : 0;
    last = at;
  }
  await tester.tap(finder.hitTestable().first);
  await tester.pump(const Duration(milliseconds: 100));
}

/// What Android says this app has sent, in bytes (null elsewhere).
Future<int?> sentBytes() async =>
    Platform.isAndroid ? Core.platform.invokeMethod<int>('sentBytes') : null;

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets(
    'the first screen, making a vault, using it, and deleting it both ways send nothing',
    (tester) async {
      // Typing goes through the tests' own stand-in for the keyboard, not
      // the phone's: Android's own keyboard, still holding what it was last
      // given, put that back over what the test typed (an empty master
      // password field, on Android's emulator).
      if (!tester.testTextInput.isRegistered) {
        tester.testTextInput.register();
        addTearDown(tester.testTextInput.unregister);
      }
      final before = await sentBytes();
      // The core's network recorder, where it has one (the core's test
      // hooks: Linux's run in CI, not the emulator's release-built core).
      var recording = false;
      try {
        Core().testNetwork(true);
        recording = true;
      } on ArgumentError {
        recording = false;
      }
      // A folder of the test's own, with nothing in it: a first start.
      final dir = Directory.systemTemp.createTempSync('pb-local-vault-');
      Core().openAt(dir.path);
      // What main does as the app starts: no update check at a first start.
      checkOnStart(Core().accounts());
      await tester.pumpWidget(const PassBundleApp());
      final size = tester.view.physicalSize / tester.view.devicePixelRatio;
      final wide = size.width >= wideWidth;

      // The first screen: three ways in.
      await pumpUntil(tester, find.text('Use PassBundle without an account'));
      expect(find.text('Sign in'), findsOneWidget);
      expect(find.text('Create account'), findsOneWidget);
      await tapWhenStill(tester, find.text('Use PassBundle without an account'));
      await pumpUntil(tester, find.text(vaultSentences.first));

      // Each problem, in the core's words.
      Future<void> type(String password, [String? again]) async {
        await tester.enterText(
          find.byKey(const ValueKey('vault-password')),
          password,
        );
        await tester.enterText(
          find.byKey(const ValueKey('vault-password-again')),
          again ?? password,
        );
        await tester.pump(const Duration(milliseconds: 200));
      }

      await type('Zr4#p');
      await pumpUntil(tester, find.text('Use at least 12 characters.'));
      await type('password password');
      await pumpUntil(
        tester,
        find.text(
          'This password is too easy to guess. Make it longer, or use Suggest one.',
        ),
      );
      await type(composed, 'Hx7\$kTq2-Rn5!wBz8mc');
      await pumpUntil(tester, find.text('The two master passwords don\'t match.'));
      // Suggest one: both fields, and the core takes it.
      await tapWhenStill(tester, find.byKey(const ValueKey('suggest-one')));
      final suggested = tester
          .widget<TextField>(find.byKey(const ValueKey('vault-password')))
          .controller!
          .text;
      expect(suggested.split('-').length, greaterThanOrEqualTo(6));
      expect(find.text('The two master passwords don\'t match.'), findsNothing);

      // Typed composed, the second time decomposed: the same.
      await type(composed, decomposed);
      expect(find.text('The two master passwords don\'t match.'), findsNothing);
      final make = find.descendant(
        of: find.byKey(const ValueKey('make-vault')),
        matching: find.byType(FilledButton),
      );
      bool mayMake() => tester.widget<FilledButton>(make).onPressed != null;
      // Nothing is saved until the box is ticked.
      expect(mayMake(), isFalse);
      expect(Directory('${dir.path}/local').existsSync(), isFalse);
      await tester.enterText(find.byKey(const ValueKey('vault-name')), 'Home');
      await tapWhenStill(tester, find.byKey(const ValueKey('understand-no-reset')));
      // Where this copy checks for updates itself, the question: no.
      if (find.byKey(const ValueKey('updates-dont')).evaluate().isNotEmpty) {
        expect(mayMake(), isFalse);
        await tapWhenStill(tester, find.byKey(const ValueKey('updates-dont')));
      }
      expect(mayMake(), isTrue);
      await tapWhenStill(tester, find.byKey(const ValueKey('make-vault')));
      await pumpUntil(tester, find.text('Your vault is ready'));
      expect(
        Core().setPreferences({'lockAfterMinutes': 15, 'lockOnSleep': false}).ok,
        isTrue,
      );
      await tapWhenStill(tester, find.byKey(const ValueKey('open-vault')));
      await pumpUntil(tester, find.byType(VaultScreen));

      // Locked, then a wrong master password, then the right one, typed
      // decomposed.
      Future<void> lock() async {
        await tapWhenStill(
          tester,
          wide ? find.text('Lock') : find.byTooltip('Lock'),
        );
        await pumpUntil(tester, find.text('Unlock Home'));
      }

      final unlockField = find.byKey(const ValueKey('local-unlock-password'));
      Future<void> unlock(String password) async {
        await tester.enterText(unlockField, password);
        FocusManager.instance.primaryFocus?.unfocus();
        await tester.pump(const Duration(milliseconds: 300));
        // What goes to the core is what was typed, every code unit of it.
        expect(
          tester.widget<TextField>(unlockField).controller!.text.codeUnits,
          password.codeUnits,
          reason: 'the master password field, as Unlock is tapped',
        );
        await tapWhenStill(tester, find.text('Unlock'));
      }

      await lock();
      await unlock('not it at all');
      await pumpUntil(tester, find.text('That master password isn\'t right.'));
      await unlock(decomposed);
      try {
        await pumpUntil(tester, find.byType(VaultScreen));
      } on TestFailure catch (e) {
        // Which side: the core, given the same password straight, and
        // typed composed.
        final straight = await Core.localOpen(decomposed);
        final asMade = await Core.localOpen(composed);
        throw TestFailure(
          '$e\nThe core given it straight: ${straight.body}; composed: '
          '${asMade.body}',
        );
      }

      // An item made.
      await tapWhenStill(
        tester,
        wide ? find.text('New') : find.byTooltip('New item'),
      );
      await tapWhenStill(tester, find.text('Login'));
      await pumpUntil(tester, find.widgetWithText(TextField, 'Name'));
      await tester.enterText(find.widgetWithText(TextField, 'Name'), 'Mail');
      await tester.enterText(
        find.widgetWithText(TextField, 'Username'),
        'ana@example.test',
      );
      await tapWhenStill(tester, find.text('Save'));
      await pumpUntil(tester, find.text('Saved'));

      /// Opens an item: on a phone, found by searching for it.
      Future<void> open(String name) async {
        if (!wide) {
          await tester.enterText(
            find.byType(TextField).first,
            name.split(' ').last.toLowerCase(),
          );
          await tester.pump(const Duration(milliseconds: 300));
        }
        await tapWhenStill(
          tester,
          wide ? find.widgetWithText(ItemRow, name) : find.text(name).last,
        );
      }

      /// Back to all the items: on a phone, the search cleared and the
      /// place left.
      Future<void> home() async {
        if (wide) {
          await tapWhenStill(
            tester,
            find.descendant(
              of: find.byType(Sidebar),
              matching: find.text('All items'),
            ),
          );
          return;
        }
        if (find.byTooltip('Clear the search').evaluate().isNotEmpty) {
          await tapWhenStill(tester, find.byTooltip('Clear the search'));
        }
        if (find.byTooltip('Back to all items').evaluate().isNotEmpty) {
          await tapWhenStill(tester, find.byTooltip('Back to all items'));
        }
      }

      /// Archive or the trash, as a place.
      Future<void> go(String place) async {
        await home();
        await tapWhenStill(
          tester,
          wide
              ? find.descendant(
                  of: find.byType(Sidebar),
                  matching: find.text(place),
                )
              : find.byKey(ValueKey(place.toLowerCase())),
        );
      }

      // Edited.
      await open('Mail');
      await tapWhenStill(tester, find.widgetWithText(OutlinedButton, 'Edit'));
      await pumpUntil(tester, find.widgetWithText(TextField, 'Mail'));
      await tester.enterText(
        find.widgetWithText(TextField, 'Mail'),
        'Home mail',
      );
      await tapWhenStill(tester, find.text('Save'));
      await pumpUntil(tester, find.text('Saved the changes'));
      // Archived (a phone's page closes), and back.
      await tapWhenStill(tester, find.byKey(const ValueKey('archive-item')));
      await pumpUntil(tester, find.text('Moved Home mail to Archive.'));
      await go('Archive');
      await open('Home mail');
      await tapWhenStill(tester, find.byKey(const ValueKey('archive-item')));
      await pumpUntil(tester, find.text('Moved Home mail out of Archive.'));
      // Trashed, and restored.
      await home();
      await open('Home mail');
      await tapWhenStill(tester, find.byTooltip('Move to trash'));
      // "Moved Home mail out of Archive." has Undo, so it stays until it's
      // dismissed, and the next message waits behind it.
      for (final messenger in tester.stateList<ScaffoldMessengerState>(
        find.byType(ScaffoldMessenger),
      )) {
        messenger.removeCurrentSnackBar();
      }
      await tapWhenStill(tester, find.widgetWithText(FilledButton, 'Move to trash'));
      await pumpUntil(tester, find.text('Moved Home mail to the trash.'));
      await go('Trash');
      await open('Home mail');
      await tapWhenStill(tester, find.byTooltip('Restore'));
      await pumpUntil(tester, find.text('Restored Home mail.'));
      await home();
      expect(
        Core().list('').map((i) => i['name']),
        ['Home mail'],
        reason: 'back from the trash, out of Archive',
      );

      // Deleted with its master password and its name, from its lock screen.
      await lock();
      await tapWhenStill(tester, find.byKey(const ValueKey('local-delete')));
      await pumpUntil(tester, find.text('Delete Home?'));
      await tester.enterText(
        find.byKey(const ValueKey('delete-password')),
        composed,
      );
      await tester.enterText(find.byKey(const ValueKey('delete-name')), 'Home');
      await tester.pump(const Duration(milliseconds: 200));
      await tapWhenStill(tester, find.byKey(const ValueKey('delete-vault')));
      await pumpUntil(tester, find.text('Use PassBundle without an account'));
      expect(Directory('${dir.path}/local').listSync(), isEmpty);

      // Another, deleted without its master password: its name and "delete".
      await tapWhenStill(tester, find.text('Use PassBundle without an account'));
      await pumpUntil(tester, find.byKey(const ValueKey('vault-password')));
      await tester.enterText(find.byKey(const ValueKey('vault-name')), 'Travel');
      await type(composed);
      await tapWhenStill(tester, find.byKey(const ValueKey('understand-no-reset')));
      if (find.byKey(const ValueKey('updates-dont')).evaluate().isNotEmpty) {
        await tapWhenStill(tester, find.byKey(const ValueKey('updates-dont')));
      }
      await tapWhenStill(tester, find.byKey(const ValueKey('make-vault')));
      await pumpUntil(tester, find.text('Your vault is ready'));
      await tapWhenStill(tester, find.byKey(const ValueKey('open-vault')));
      await pumpUntil(tester, find.byType(VaultScreen));
      await tapWhenStill(
        tester,
        wide ? find.text('Lock') : find.byTooltip('Lock'),
      );
      await pumpUntil(tester, find.text('Unlock Travel'));
      await tapWhenStill(tester, find.byKey(const ValueKey('local-delete')));
      await tapWhenStill(
        tester,
        find.byKey(const ValueKey('forgot-master-password')),
      );
      await tester.enterText(find.byKey(const ValueKey('delete-name')), 'Travel');
      await tester.enterText(find.byKey(const ValueKey('delete-word')), 'delete');
      await tester.pump(const Duration(milliseconds: 200));
      await tapWhenStill(tester, find.byKey(const ValueKey('delete-vault')));
      await pumpUntil(tester, find.text('Use PassBundle without an account'));
      expect(Directory('${dir.path}/local').listSync(), isEmpty);

      // Nothing was sent.
      if (recording) {
        expect(Core().testNetwork(false), isEmpty);
      }
      final after = await sentBytes();
      if (before != null) {
        expect(after, before, reason: 'bytes Android says PassBundle sent');
      }
      dir.deleteSync(recursive: true);
    },
  );
}
