// A vault that stays on this device beside accounts, on a phone (an Android
// emulator; tools/android-app-test.sh, after local_vault_test.dart): the
// account menu lists it with "On this device only" and "Delete this vault",
// switches between it and an account, and at five accounts and vaults in all
// it says so, and a sixth of either is refused before anything is sent. The
// accounts are the sample vault (fixtures.g.dart, which
// tools/phone-test-fixtures.sh makes), kept as if signed in.
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

import 'package:passbundle/autofill_offer.dart';
import 'package:passbundle/core.dart';
import 'package:passbundle/local_vault.dart';
import 'package:passbundle/main.dart';
import 'package:passbundle/unlock_offer.dart';
import 'package:passbundle/vault.dart';

import 'fixtures.g.dart';

/// A strong master password for the vault.
const vaultPassword = 'Zr4#pLq8-vWm2!xKt9sb';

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

/// The sample vault as four accounts kept here, as if signed in, each in
/// its own folder (as the core keeps them): their ids, the first shown.
List<String> keepAccounts(String dir) {
  final settings = jsonDecode(sampleSettings) as Map<String, dynamic>;
  final ids = <String>[];
  for (var i = 0; i < 4; i++) {
    final id = '$i'.padLeft(32, 'a');
    ids.add(id);
    final folder = Directory('$dir/accounts/$id')..createSync(recursive: true);
    File('${folder.path}/settings.json').writeAsStringSync(
      jsonEncode({...settings, 'email': 'menu$i@example.test'}),
    );
    File('${folder.path}/sync.json').writeAsStringSync(sampleSync);
    File('${folder.path}/preferences.json').writeAsStringSync(
      jsonEncode({'lockAfterMinutes': 15, 'lockOnSleep': false}),
    );
  }
  File('$dir/accounts.json').writeAsStringSync(
    jsonEncode({
      'accounts': [
        for (final id in ids) {'id': id},
      ],
      'active': ids.first,
    }),
  );
  return ids;
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets(
    'the account menu lists a vault on this device beside the accounts, and five in all: the sixth is refused',
    (tester) async {
      // Typing goes through the tests' own stand-in for the keyboard, not
      // the phone's: Android's own keyboard, still holding what it was last
      // given, put that back over what the test typed (an empty master
      // password field, on Android's emulator).
      if (!tester.testTextInput.isRegistered) {
        tester.testTextInput.register();
        addTearDown(tester.testTextInput.unregister);
      }
      final dir = Directory.systemTemp.createTempSync('pb-local-menu-').path;
      final first = keepAccounts(dir).first;
      Core().openAt(dir);
      // Not about the offers after unlocking (phone_test.dart is).
      declineOffer();
      putOffAutofill();
      await tester.pumpWidget(const PassBundleApp());
      await pumpUntil(tester, find.text('Unlock PassBundle'));
      await tester.enterText(find.byType(TextField), samplePassword);
      await tapWhenStill(tester, find.text('Unlock'));
      await pumpUntil(tester, find.byType(VaultScreen));

      // From the vault's header: the accounts, and a new vault.
      await tapWhenStill(tester, find.byTooltip('Accounts'));
      await tapWhenStill(tester, find.byKey(const ValueKey('new-vault')));
      await pumpUntil(tester, find.byKey(const ValueKey('vault-password')));
      await tester.enterText(find.byKey(const ValueKey('vault-name')), 'Home');
      await tester.enterText(
        find.byKey(const ValueKey('vault-password')),
        vaultPassword,
      );
      await tester.enterText(
        find.byKey(const ValueKey('vault-password-again')),
        vaultPassword,
      );
      await tester.pump(const Duration(milliseconds: 200));
      await tapWhenStill(
        tester,
        find.byKey(const ValueKey('understand-no-reset')),
      );
      if (find.byKey(const ValueKey('updates-dont')).evaluate().isNotEmpty) {
        await tapWhenStill(tester, find.byKey(const ValueKey('updates-dont')));
      }
      await tapWhenStill(tester, find.byKey(const ValueKey('make-vault')));
      await pumpUntil(tester, find.text('Your vault is ready'));
      final home = Core.account;
      expect(Core.isLocal(home), isTrue);
      expect(
        Core().setPreferences({'lockAfterMinutes': 15, 'lockOnSleep': false}).ok,
        isTrue,
      );
      await tapWhenStill(tester, find.byKey(const ValueKey('open-vault')));
      await pumpUntil(tester, find.byType(VaultScreen));

      // The menu: the vault by its name, "On this device only", and Delete
      // this vault where an account has Sign out; five in all.
      await tapWhenStill(tester, find.byTooltip('Accounts'));
      await pumpUntil(tester, find.byKey(ValueKey('account-$home')));
      expect(find.text(onThisDeviceOnly), findsWidgets);
      expect(find.text('Delete this vault'), findsOneWidget);
      expect(
        find.text('Up to 5 accounts and vaults on this device'),
        findsOneWidget,
      );
      expect(find.byKey(const ValueKey('new-vault')), findsNothing);
      // To the account: still open.
      await tapWhenStill(tester, find.byKey(ValueKey('account-$first')));
      await pumpUntil(tester, find.byType(VaultScreen));
      expect(Core.account, first);
      await tapWhenStill(tester, find.byTooltip('Accounts'));
      await pumpUntil(tester, find.text('Sign out of menu0@example.test'));
      await tapWhenStill(tester, find.byKey(ValueKey('account-$home')));
      await pumpUntil(tester, find.byType(VaultScreen));
      expect(Core.account, home);

      // A sixth account, and a sixth vault, refused before anything's sent.
      const sixth =
          'PassBundle keeps up to 5 accounts and vaults on this device. Delete a vault or sign out of an account to add another.';
      final signedIn = await Core.signIn(
        'https://vault.example.test',
        'six@example.test',
        'pw',
      );
      expect(signedIn.error, sixth);
      final made = await Core.localMake('', vaultPassword);
      expect(made.error, sixth);
      Directory(dir).deleteSync(recursive: true);
    },
  );
}
