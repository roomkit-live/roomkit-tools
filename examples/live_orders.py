"""Spoken stop commands and window-only or isolated browser confirmations."""

import re
import unicodedata

STOP = re.compile(r"^\s*(?:stop|arr[êe]te[sz]?|annule[sz]?|interromps)\b", re.I)


def words(text):
    plain = unicodedata.normalize("NFKD", text.casefold())
    return " ".join(
        re.findall(r"[a-z0-9]+", "".join(c for c in plain if not unicodedata.combining(c)))
    )


# Match an imperative or request, not an isolated mention of a tool, a
# question about a past action, or a description of what the screen says.
REQUEST = (
    r"(?:^(?:(?:ok|oui|ouais|vas y|allez|alors|maintenant|puis|et|s il te plait) )*"
    r"|\b(?:tu (?:peux|pourrais|veux bien)|peux tu|pourrais tu|vous pouvez|"
    r"pouvez vous|j aimerais? que tu|je veux que tu|merci de|puis|ensuite) )"
    r"(?:(?:aller|juste|maintenant|simplement|me|le|la|y|bien) )*"
)
CLICK = re.compile(
    r"(?:" + REQUEST + r"|\b(?:tu es|t es) cense (?:a )?(?:l )?)"
    r"(?:clique[rzs]?|clic|fai[ts] un clic|appu(?:ie[rz]?|yer) sur (?:le bouton|play|lecture))\b"
)
OPEN = re.compile(REQUEST + r"(?:ouvre[sz]?|ouvrir|lance[rzs]?|demarre[rzs]?|va sur|aller sur)\b")
YES = re.compile(
    r"(?:oui|ouais|ok|d accord|je confirme|confirme|vas y|va y|fais le|fais la|go)"
    r"(?: (?:je confirme|vas y|fais le|fais la|s il te plait|merci))*"
    r"(?: mais (?:tu es|t es) pas cense (?:re)?demander (?:de )?confirmation)?"
)
CLICK_REPLY = re.compile(
    r"(?:(?:oui|ouais|ok|vas y) )?clique(?: dessus| sur (?:le bouton|l icone))?"
)
NEGATIVE = re.compile(r"\b(?:non|pas|jamais|ne|sans|attends?|arrete|annule|stop|surtout pas)\b")


class SpokenOrder:
    """Track the actions authorized by a single finalized utterance."""

    def __init__(self, text):
        self.raw = text.casefold()
        self.text = words(text)
        # A correction can start with "non". Only lift that prefix for a
        # new request. Any remaining negation still vetoes the action.
        correction = re.sub(r"^(?:(?:mais )?non )+", "", self.text)
        if correction != self.text and CLICK.search(correction):
            self.text = correction
        self.negative = bool(NEGATIVE.search(self.text))
        self.yes = bool(YES.fullmatch(self.text))
        self.click_reply = bool(CLICK_REPLY.fullmatch(self.text))
        self.click = not self.negative and bool(CLICK.search(self.text))
        self.open = not self.negative and bool(OPEN.search(self.text))
        self.used = set()

    def names(self, name):
        return f" {words(name)} " in f" {self.text} "

    def homepage(self, origin):
        # Word normalization loses dots. Never let a subdomain or a path
        # stand in for approval of a different homepage.
        host = re.escape(origin.removeprefix("https://"))
        return self.open and bool(
            re.search(rf"(?:^|\s)(?:https://)?{host}/?[.!?,]?(?=\s|$)", self.raw)
        )

    def direct(self, action):
        """Return the single-use authorization that matches this proposed input."""
        if self.negative:
            return None
        kind = action["type"]
        if kind in {"click", "click_element"} and self.click:
            return "click"
        if kind == "drag" and re.search(REQUEST + r"(?:glisse[rz]?|fais glisser)\b", self.text):
            return kind
        if kind == "set_window_frame" and re.search(
            REQUEST + r"(?:deplace|redimensionne|agrandi|redui|mets|place)\w*\b.*\bfenetre\b",
            self.text,
        ):
            return kind
        if kind == "press_key" and not action.get("modifiers"):
            keys = {
                "enter": "entree",
                "return": "entree",
                "delete": "supprimer",
                "backspace": "retour arriere",
            }
            key = keys.get(action["key"].casefold())
            if key and re.search(
                REQUEST + rf"(?:appuie[rz]? sur|presse[rz]?) (?:la touche )?{key}\b", self.text
            ):
                return kind
        return None
