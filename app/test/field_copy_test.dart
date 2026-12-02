// Copy and Cut in a field that can show a secret (secret_copy.dart), against
// the real core (PB_CORE_LIB). Shown, the master password's and an item's
// password's Copy and Cut, from the field's menu, the keyboard, and the
// Mac's Edit menu (main.dart), go through the core, which copies them as
// secrets (on a phone, through the phone's own code), and never through
// Flutter's clipboard. Hidden, the field offers neither. A field that isn't
// a secret (a username) copies through Flutter, as before. Every field the
// editor and the lock screen hide copies this way. On a computer the core
// uses the real clipboard, as the generator's Copy does in app_test.dart:
// CI's Linux has no display, so there the core says it couldn't, and Cut
// keeps what was typed.
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:passbundle/core.dart';
import 'package:passbundle/main.dart';
import 'package:passbundle/secret_copy.dart';

import 'launch_fixes_test.dart' show computer, edit, phone, setSize, unlock;
import 'support.dart';

/// Made up, typed into a field.
const typed = 'not-a-real-password-12';

/// What reached Flutter's own clipboard: each `Clipboard.setData`'s data.
List<Object?> watchFlutterClipboard(WidgetTester tester) {
  final setData = <Object?>[];
  final messenger = tester.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') setData.add(call.arguments);
    return null;
  });
  addTearDown(
    () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
  );
  return setData;
}

/// The field focused, with [start] to [end] of its text selected, as a
/// person selects it.
Future<EditableTextState> select(
  WidgetTester tester,
  Finder field,
  int start,
  int end,
) async {
  final state = tester.state<EditableTextState>(
    find.descendant(of: field, matching: find.byType(EditableText)),
  );
  state.userUpdateTextEditingValue(
    state.textEditingValue.copyWith(
      selection: TextSelection(baseOffset: start, extentOffset: end),
    ),
    SelectionChangedCause.toolbar,
  );
  await tester.pump();
  return state;
}

/// Control and a key (tests are Android's, whose shortcuts take Control).
Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await tester.sendKeyEvent(key);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await tester.pump();
}

/// The Mac's Edit menu, Cut or Copy, as MainFlutterWindow.swift sends it.
Future<void> editMenu(WidgetTester tester, String method) async {
  await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
    'passbundle/computer',
    const StandardMethodCodec().encodeMethodCall(MethodCall(method)),
    (_) {},
  );
  await tester.pump();
}

/// An entry of the field's menu.
Finder inMenu(String label) => find.descendant(
  of: find.byType(AdaptiveTextSelectionToolbar),
  matching: find.text(label),
);

/// The field's menu, opened over what's selected.
Future<void> openMenu(WidgetTester tester, EditableTextState state) async {
  state.showToolbar();
  await tester.pump();
}

String textOf(WidgetTester tester, Finder field) =>
    tester.widget<TextField>(field).controller!.text;

/// What a Copy through the core says on a computer: it clears in 30
/// seconds, or on CI's Linux, with no display, that the clipboard couldn't
/// be used.
final saidOnComputer = find.textContaining(
  Platform.isLinux
      ? RegExp('clears in 30 seconds|clipboard')
      : RegExp('It clears in 30 seconds'),
);

/// The core copied it, so it's on the clipboard and clears in 30 seconds.
final copied = find.text('Copied. It clears in 30 seconds.');

/// Takes away what the last Copy said, so the next one's words are new.
Future<void> forgetMessages(WidgetTester tester, Finder field) async {
  ScaffoldMessenger.of(tester.element(field)).removeCurrentSnackBar();
  await tester.pump();
}

/// Nothing happens: a few frames, then nothing said.
Future<void> nothingSaid(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 100));
  expect(saidOnComputer, findsNothing);
  expect(copied, findsNothing);
}

void main() {
  setUpAll(loadFonts);

  testWidgets(
    'on a computer, the master password, shown, copies and cuts through the core from its menu, the keyboard, and the Mac\'s Edit menu; hidden, it offers neither',
    (tester) async {
      setSize(tester, computer);
      openSample();
      await tester.pumpWidget(const PassBundleApp());
      final flutters = watchFlutterClipboard(tester);
      final field = find.byType(TextField);
      await tester.enterText(field, typed);
      await tester.pump();

      // Hidden: no Copy or Cut in its menu, and the keys and the Edit menu
      // do nothing.
      var state = await select(tester, field, 0, 4);
      await openMenu(tester, state);
      expect(inMenu('Copy'), findsNothing);
      expect(inMenu('Cut'), findsNothing);
      state.hideToolbar();
      await press(tester, LogicalKeyboardKey.keyC);
      await press(tester, LogicalKeyboardKey.keyX);
      await editMenu(tester, 'copy');
      await editMenu(tester, 'cut');
      await nothingSaid(tester);
      expect(textOf(tester, field), typed);

      await tester.tap(find.byTooltip('Show'));
      await tester.pump();

      // Control-C.
      await select(tester, field, 0, 4);
      await press(tester, LogicalKeyboardKey.keyC);
      await pumpUntil(tester, saidOnComputer);
      await forgetMessages(tester, field);

      // The menu's Copy.
      state = await select(tester, field, 0, 4);
      await openMenu(tester, state);
      expect(inMenu('Cut'), findsOneWidget);
      await tester.tap(inMenu('Copy'));
      await pumpUntil(tester, saidOnComputer);
      await forgetMessages(tester, field);

      // The Mac's Edit menu.
      await select(tester, field, 0, 4);
      await editMenu(tester, 'copy');
      await pumpUntil(tester, saidOnComputer);
      await forgetMessages(tester, field);
      expect(textOf(tester, field), typed);

      // Control-X: out of the field once it's copied; where the clipboard
      // can't be used, it stays.
      await select(tester, field, 0, 4);
      await press(tester, LogicalKeyboardKey.keyX);
      await pumpUntil(tester, saidOnComputer);
      expect(
        textOf(tester, field),
        copied.evaluate().isEmpty ? typed : typed.substring(4),
      );

      // None of it went through Flutter's clipboard.
      expect(flutters, isEmpty);
    },
  );

  testWidgets(
    'on a phone, the master password, shown, copies and cuts through the phone\'s own code, which takes it from the core',
    (tester) async {
      final phoneCode = PhoneStandIn(tester);
      setSize(tester, phone);
      openSample();
      await tester.pumpWidget(const PassBundleApp());
      final flutters = watchFlutterClipboard(tester);
      final field = find.byType(TextField);
      await tester.enterText(field, typed);
      await tester.tap(find.byTooltip('Show'));
      await tester.pump();
      const asked = {'id': '', 'what': 'typed'};

      // The menu's Copy: never the value itself, which the phone's code
      // takes from the core, for the account shown.
      var state = await select(tester, field, 0, 4);
      await openMenu(tester, state);
      await tester.tap(inMenu('Copy'));
      await pumpUntil(tester, copied);
      expect(phoneCode.copied, [
        {'account': Core.account, ...asked},
      ]);
      expect(textOf(tester, field), typed);
      await forgetMessages(tester, field);

      // Control-X, then the menu's Cut: each copies, then takes it out.
      await select(tester, field, 0, 4);
      await press(tester, LogicalKeyboardKey.keyX);
      await pumpUntil(tester, copied);
      expect(textOf(tester, field), typed.substring(4));
      await forgetMessages(tester, field);
      state = await select(tester, field, 0, 2);
      await openMenu(tester, state);
      await tester.tap(inMenu('Cut'));
      await pumpUntil(tester, copied);
      expect(textOf(tester, field), typed.substring(6));
      expect(phoneCode.copied, [
        for (var i = 0; i < 3; i++) {'account': Core.account, ...asked},
      ]);
      expect(flutters, isEmpty);
    },
  );

  testWidgets(
    'in the editor, a shown password copies through the core, and the username, which isn\'t a secret, through Flutter as before',
    (tester) async {
      await unlock(tester, computer);
      await edit(tester, 'Backup service');
      final flutters = watchFlutterClipboard(tester);
      final password = find.widgetWithText(TextField, 'Password');
      final username = find.widgetWithText(TextField, 'Username');
      final secret = textOf(tester, password);
      expect(secret.length, greaterThan(4));

      // Hidden.
      var state = await select(tester, password, 0, 4);
      await openMenu(tester, state);
      expect(inMenu('Copy'), findsNothing);
      state.hideToolbar();
      await press(tester, LogicalKeyboardKey.keyC);
      await nothingSaid(tester);

      // Shown.
      await tester.tap(find.byTooltip('Show').first);
      await tester.pump();
      await select(tester, password, 0, 4);
      await press(tester, LogicalKeyboardKey.keyC);
      await pumpUntil(tester, saidOnComputer);
      expect(textOf(tester, password), secret);
      expect(flutters, isEmpty);
      await forgetMessages(tester, password);

      // The username: Flutter's own Copy, from the keyboard and the menu.
      final name = textOf(tester, username);
      expect(name, isNotEmpty);
      await select(tester, username, 0, name.length);
      await press(tester, LogicalKeyboardKey.keyC);
      state = await select(tester, username, 0, name.length);
      await openMenu(tester, state);
      await tester.tap(inMenu('Copy'));
      await tester.pump();
      expect(flutters, [
        {'text': name},
        {'text': name},
      ]);
      await nothingSaid(tester);
    },
  );

  testWidgets(
    'every field the editor and the lock screen hide copies through the core once shown',
    (tester) async {
      /// The labels of the fields hidden now, each checked to be a secret
      /// field: Copy and Cut through the core, from its menu and the
      /// keyboard.
      Set<String> hiddenAreSecretFields() {
        final labels = <String>{};
        for (final element in find
            .byWidgetPredicate((w) => w is TextField && w.obscureText)
            .evaluate()) {
          final field = element.widget as TextField;
          final label = find
              .descendant(of: find.byWidget(field), matching: find.byType(Text))
              .evaluate()
              .map((e) => (e.widget as Text).data)
              .whereType<String>()
              .first;
          expect(field.contextMenuBuilder, SecretCopy.menu, reason: label);
          expect(
            find.ancestor(
              of: find.byWidget(field),
              matching: find.byWidgetPredicate(
                (w) => w is SecretCopy && w.secret,
              ),
            ),
            findsOneWidget,
            reason: label,
          );
          labels.add(label);
        }
        return labels;
      }

      /// The editor's hidden fields, scrolled through from the top: the
      /// list builds only what's near the screen (as launch_fixes_test.dart
      /// does).
      Future<Set<String>> editorsHiddenAreSecretFields() async {
        final list = find
            .descendant(of: find.byType(Dialog), matching: find.byType(Scrollable))
            .first;
        final labels = <String>{};
        for (var i = 0; i < 12; i++) {
          labels.addAll(hiddenAreSecretFields());
          await tester.drag(list, const Offset(0, -200));
          await tester.pumpAndSettle();
        }
        await tester.tap(find.byTooltip('Cancel'));
        await tester.pumpAndSettle();
        return labels;
      }

      setSize(tester, const Size(1280, 1400));
      openSample();
      await tester.pumpWidget(const PassBundleApp());
      expect(hiddenAreSecretFields(), {'Master password'});
      await tester.enterText(find.byType(TextField), samplePassword);
      await tester.tap(find.text('Unlock'));
      await pumpUntil(tester, find.text('Example Mail'));
      await pumpUntil(
        tester,
        find.textContaining('Sign in again to get changes'),
      );

      await edit(tester, 'Backup service');
      expect(await editorsHiddenAreSecretFields(), {
        'Password',
        'One-time code secret (optional)',
        'API key',
      });
      await edit(tester, 'Everyday card');
      expect(await editorsHiddenAreSecretFields(), {
        'Number',
        'Security code',
      });
      await edit(tester, 'Ana at home');
      expect(await editorsHiddenAreSecretFields(), {
        'Social Security number',
        'Passport number',
        'License number',
      });
    },
  );
}
