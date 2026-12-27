"""Check foreground contracts with no display capture or input delivery."""

import sys
import unittest
from unittest.mock import Mock, patch

from roomkit_tools import UnsupportedResourceError
from roomkit_tools import foreground as fg

POINT = (3, 4)
WINDOW = (9, 11, 1, 2, 30, 40)
GESTURES = {
    "Move": (POINT,),
    "Click": (POINT,),
    "DoubleClick": (POINT,),
    "RightClick": (POINT,),
    "LongPress": (POINT,),
    "Scroll": (POINT, -3),
    "Text": ("écran",),
    "Press": ("x", ("cmd",)),
}


class DesktopContracts(unittest.TestCase):
    def test_snapshot_partitions_and_button_use_the_same_geometry(self):
        frame = (b"\x11\x22\x33", 1, 1)
        with patch.object(fg, "_host") as get:
            native = get.return_value
            native._capture.return_value = 17, frame, [WINDOW], [], [WINDOW]
            snap = fg.capture(9)
            native._capture.assert_called_once_with(9)
            self.assertEqual(snap.keyboard_owner, 17)
            self.assertEqual(snap.pixels, frame)
            self.assertEqual(snap.windows, [fg.DesktopWindow(*WINDOW)])
            self.assertEqual(snap.background, [])
            self.assertEqual(snap.panels, snap.windows)
            self.assertNotIn("pixels", repr(snap))
            native._sheet_button.return_value = WINDOW, 2**63 + 1
            self.assertEqual(fg.sheet_button(POINT, snap.windows), (snap.windows[0], 2**63 + 1))
            native._sheet_button.assert_called_once_with(POINT, [WINDOW])
            native._sheet_button.return_value = None
            self.assertIsNone(fg.sheet_button(POINT, []))

    def test_inspection_and_readiness_forward_arguments_verbatim(self):
        with patch.object(fg, "_host") as get:
            for fn, args in (
                (fg.focused_pid, ()),
                (fg.focused_labels, ()),
                (fg.focused_secure, ()),
                (fg.focused_text, ()),
                (fg.application_exited, (7,)),
                (fg.has_modal_dialog, (7,)),
                (fg.button_labels, (POINT,)),
                (fg.control_labels, (POINT,)),
                (fg.close_owner, (POINT,)),
                (fg.menu_bar_item, (POINT,)),
                (fg.panel_hit, (POINT,)),
                (fg.quit_menu_item, (7, POINT)),
                (fg.ForegroundInput.foreground_pid, ()),
                (fg.ForegroundInput.check_ready, (7, POINT)),
            ):
                method = getattr(get.return_value, "_" + fn.__name__)
                self.assertIs(fn(*args), method.return_value)
                method.assert_called_once_with(*args)

    def test_travel_retains_state_and_holds_are_released_on_failure(self):
        with patch.object(fg, "_host") as get:
            native = get.return_value
            travel = fg.PointerTravel()
            native._PointerTravel.return_value.advance.side_effect = (False, True)
            self.assertFalse(fg.PointerTravel.advance(travel, POINT))
            self.assertTrue(fg.PointerTravel.advance(travel, POINT))
            native._PointerTravel.assert_called_once_with()
            check = Mock(return_value=True)
            guard = native._foreground_input.return_value
            hold = fg.ForegroundInput.LongPress(POINT).begin(9, check)
            native._foreground_input.assert_called_once_with("LongPress", POINT, 9, check, False)
            with self.assertRaises(InterruptedError), hold:
                self.assertIs(hold.poll(), guard.poll.return_value)
                raise InterruptedError
            guard.release.assert_called_once_with()

    @unittest.skipIf(sys.platform == "darwin", "unsupported platform")
    def test_unsupported_host_refuses_access_before_callback(self):
        check = Mock()
        for call in (
            lambda: fg.capture(1),
            fg.focused_labels,
            fg.focused_secure,
            fg.focused_text,
            lambda: fg.ForegroundInput.Text("test").send(1, check),
            lambda: fg.PointerTravel.advance(fg.PointerTravel(), POINT),
        ):
            with self.assertRaises(UnsupportedResourceError):
                call()
        check.assert_not_called()


@unittest.skipUnless(sys.platform == "darwin", "requires the macOS bindings")
class NativeSafeguards(unittest.TestCase):
    def test_all_variants_recheck_and_honor_revocation(self):
        for name, args in GESTURES.items():
            with self.subTest(gesture=name):
                gesture = getattr(fg.ForegroundInput, name)(*args)
                for operation in (gesture.begin, gesture.send):
                    check = Mock(return_value=False)
                    with self.assertRaises(UnsupportedResourceError):
                        operation(1, check)
                    check.assert_called_once_with()

    def test_invalid_or_failed_approval_never_authorizes_input(self):
        gesture = fg.ForegroundInput.Click(POINT)
        with self.assertRaisesRegex(ValueError, "revoked"):
            gesture.send(1, Mock(side_effect=ValueError("revoked")))
        with self.assertRaises(TypeError):
            gesture.begin(1, lambda: "yes")
        with self.assertRaises(UnsupportedResourceError):
            fg.ForegroundInput.check_ready(-1, None)
        with self.assertRaises(OverflowError):
            fg.ForegroundInput.Move((-1, 0)).send(1, lambda: False)

    def test_native_queries_are_bound_without_reading_the_desktop(self):
        for name in (
            "capture",
            "button_labels",
            "control_labels",
            "close_owner",
            "sheet_button",
            "panel_hit",
            "focused_pid",
            "focused_labels",
            "focused_secure",
            "focused_text",
            "application_exited",
            "has_modal_dialog",
            "menu_bar_item",
            "quit_menu_item",
            "foreground_pid",
        ):
            self.assertTrue(callable(getattr(fg._host(), "_" + name)))
        self.assertFalse(fg.application_exited(-1))
        self.assertFalse(fg.has_modal_dialog(-1))
        with self.assertRaises(OverflowError):
            fg.PointerTravel.advance(fg.PointerTravel(), (-1, 0))

    def test_explicit_exit_and_drop_release_exactly_once(self):
        release = Mock()
        with fg.PointerHold.from_release(POINT, -1, release) as hold:
            release.assert_not_called()
        self.assertTrue(hold.poll())
        del hold
        release.assert_called_once_with()
        hold = fg.PointerHold.from_release(POINT, -1, release)
        del hold
        self.assertEqual(release.call_count, 2)

    def test_failed_release_propagates_and_is_not_retried(self):
        release = Mock(side_effect=ValueError("release failed"))
        with self.assertRaisesRegex(ValueError, "release failed"):
            with fg.PointerHold.from_release(POINT, -1, release):
                pass
        release.assert_called_once_with()
