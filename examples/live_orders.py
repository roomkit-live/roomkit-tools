"""Local voice policy. Only the final user transcript can grant a direct action."""

import re
import unicodedata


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
PLAYERS = {"spotify", "music", "musique", "apple music", "deezer", "tidal", "qobuz", "vlc"}
PLAYBACK = re.compile(
    REQUEST + r"(?:(?:j aimerais|je voudrais|je veux|j ai envie d) (?:bien )?)?"
    r"(?:ecouter|fais moi ecouter|jouer?|mets moi|me mettre|(?:mets|mettre) "
    r"(?=de la musique|du |la musique|en lecture)|lance[rz]? la lecture)\b"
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
        if correction != self.text and (CLICK.search(correction) or PLAYBACK.match(correction)):
            self.text = correction
        self.negative = bool(NEGATIVE.search(self.text))
        self.yes = bool(YES.fullmatch(self.text))
        self.click_reply = bool(CLICK_REPLY.fullmatch(self.text))
        self.click = not self.negative and bool(CLICK.search(self.text))
        playback = PLAYBACK.search(self.text) if not self.negative else None
        # “Mets-moi la fenêtre à gauche” is still a window command.
        if playback and re.search(r"\b(?:fenetre|plein ecran|navigateur|onglet)\b", self.text):
            playback = None
        self.playback = playback is not None
        self.player = None
        self.query = ""
        if playback:
            query = self.text[playback.end() :].strip()
            query = query.removesuffix(" s il te plait").removesuffix(" merci")
            for player in PLAYERS:
                if query.endswith(" sur " + player):
                    self.player = player
                    query = query.removesuffix(" sur " + player)
                    break
            self.query = re.sub(r"^(?:du|de la|de l|de|d) ", "", query)
        opening = OPEN.search(self.text) if not self.negative and not playback else None
        self.open = opening is not None
        self.app = ""
        if opening and not self.click:
            requested = self.text[opening.end() :].strip()
            requested = re.sub(r"^(?:l )?(?:application|appli) ", "", requested)
            self.app = requested.removesuffix(" s il te plait").removesuffix(" merci")
        self.used = set()

    def names(self, name):
        return f" {words(name)} " in f" {self.text} "

    def opens_app(self, name):
        """The complete object of a plain opening request, for a visible Dock label."""
        app = words(name)
        return bool(app) and (
            self.app == app or self.app.startswith((app + " et ", app + " puis "))
        )

    def homepage(self, origin):
        # Word normalization loses dots. Never let a subdomain or a path
        # stand in for approval of a different homepage.
        host = re.escape(origin.removeprefix("https://"))
        return self.open and bool(
            re.search(rf"(?:^|\s)(?:https://)?{host}/?[.!?,]?(?=\s|$)", self.raw)
        )

    def playback_step(self, proposal):
        """One player per request, with distinct clicks and a single search."""
        app = words(proposal.get("application", ""))
        if app not in PLAYERS or (self.player and self.player != app):
            return None
        action = proposal.get("action", {})
        kind = action.get("type")
        if kind == "mouse_click" and "x" in action:
            if sum(isinstance(step, tuple) for step in self.used) < 4:
                return (action["x"], action["y"])
        if kind == "type_text":
            text = action["text"]
            if text.isprintable() and self.query and words(text) == self.query:
                return "query"
        if kind == "press_key":
            key = action["key"].casefold()
            if action.get("modifiers") == ["cmd"] and key in {"a", "l", "f"}:
                return "cmd-" + key
            if not action.get("modifiers") and key in {"enter", "return"} and "query" in self.used:
                return "submit"
        if kind in {"mouse_move", "scroll"}:
            return kind
        return None

    def direct(self, action):
        """Return the single-use authorization that matches this proposed input."""
        if self.negative:
            return None
        kind = action["type"]
        anchor = action.get("dock_app")
        if kind == "mouse_click" and anchor and self.open and not self.click:
            if self.opens_app(anchor) and action.get("side", "on") == "on":
                return "open"
            return None
        if kind in {"mouse_click", "click", "click_element"} and self.click:
            if anchor and not (self.click_reply and "bouton" not in self.text):
                if not self.names(anchor):
                    return None
                for position, side in (
                    ("droite", "right"),
                    ("gauche", "left"),
                    ("au dessus", "above"),
                    ("en dessous", "below"),
                ):
                    if self.names(position) and action.get("side") != side:
                        return None
                if action.get("side", "on") != "on" and not any(
                    self.names(position)
                    for position in ("droite", "gauche", "au dessus", "en dessous")
                ):
                    return None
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
