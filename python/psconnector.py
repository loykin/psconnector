"""Python macro interface for psconnector-view. Standard library only.

When started from the psconnector-view bar the port comes in via PSCONNECTOR_PORT; otherwise 8650 is used.

    from psconnector import PS

    ps = PS()
    ps.osd('starting')
    ps.tap('cross')
    ps.stick('left', 0, -1); ps.sleep(0.5); ps.stick('left', 0, 0)
    w, h, rgb = ps.frame()            # RGB bytes (ps.frame_array() if numpy is installed)
    ps.wait(lambda: ps.pixel(640, 360)[0] > 200, timeout=5)

The ■ Stop button in psconnector-view sends SIGINT, which arrives as KeyboardInterrupt, so wrap cleanup
in try/finally. However the script ends, psconnector-view releases all buttons.

When the run has a time limit, check ps.should_stop() at a safe point (for example after each lap) and exit
cleanly. Macros that never check it are interrupted as soon as the limit is reached.

A macro whose macro.json has "script" instead of "cmd" runs in Pocketbox, a small Linux inside psconnector-view, with
this same file. There it reaches the console's picture and controller and nothing else: no network, no files but its own,
no standby(), snap() or set_quality(), and not the buttons ps and share. ocr() reads with Tesseract.

find(), wait_for() and cut() need numpy and Pillow.
"""
import atexit
import collections
import json
import os
import signal
import socket
import threading
import time

BUTTONS = ('up', 'down', 'left', 'right', 'l1', 'r1', 'l2', 'r2', 'cross', 'circle', 'square', 'triangle',
           'options', 'share', 'ps', 'l3', 'r3', 'touchpad')


# where psconnector-view dials this file in Pocketbox; not set outside
GUEST_PORT = os.environ.get('PSCONNECTOR_GUEST_PORT')
_guest = None

# what was chosen for the "options" of macro.json, by key
OPTIONS = json.loads(os.environ.get('PSCONNECTOR_OPTIONS') or '{}')

# where a picture was found: its center in 1280x720 coordinates, and how alike it is (1 is the same)
Found = collections.namedtuple('Found', 'x y score')


def _guest_line(port):
    """The one connection to psconnector-view in Pocketbox, which every PS shares."""
    global _guest
    if _guest is None:
        def stop(*_):
            raise KeyboardInterrupt
        signal.signal(signal.SIGTERM, stop)      # Stop comes as SIGTERM there
        with socket.create_server(('0.0.0.0', port)) as server:
            sock = server.accept()[0]
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        _guest = sock, sock.makefile('rb', 1 << 20), threading.RLock()
    return _guest


class PSError(RuntimeError):
    """psconnector-view answered 'err ...'."""


class PS:
    def __init__(self, port=None, host='127.0.0.1', timeout=10):
        self._player, self._halt, self._kept = None, threading.Event(), 0
        if GUEST_PORT:
            self._sock, self._r, self._lock = _guest_line(int(GUEST_PORT))
            return
        self._lock = threading.RLock()
        port = int(port or os.environ.get('PSCONNECTOR_PORT', 8650))
        self._sock = socket.create_connection((host, port), timeout=timeout)
        self._r = self._sock.makefile('rb')

    # ------------------------------------------------------------ low level
    def call(self, **msg):
        """Sends one command and returns the reply line ('ok ...'). Raises PSError on failure."""
        with self._lock:
            self._sock.sendall((json.dumps(msg, ensure_ascii=False) + '\n').encode())
            line = self._r.readline().decode().strip()
        if not line.startswith('ok'):
            raise PSError(line or 'no reply (is psconnector-view running?)')
        return line

    # ------------------------------------------------------------ input
    def tap(self, button, hold=0.08):
        """Presses, releases after `hold` seconds, and returns once released."""
        self.call(button=button, action='tap', hold=hold)

    def press(self, button):
        self.call(button=button, action='press')

    def release(self, button):
        self.call(button=button, action='release')

    def button(self, name, action='tap', hold=0.08):
        """Same call as the older ps5view/pscmd client: action is 'tap', 'press' or 'release'."""
        self.call(button=name, action=action, hold=hold)

    def taps(self, *buttons, hold=0.08, gap=0.05):
        """Taps several buttons in order."""
        for b in buttons:
            self.tap(b, hold)
            time.sleep(gap)

    def stick(self, which, x, y):
        """which: 'left'/'right', x and y in -1.0..1.0 (up is negative). Use 0, 0 to center."""
        self.call(stick=which, x=float(x), y=float(y))

    def release_all(self):
        """Releases all buttons and centers both sticks."""
        self.call(release_all=True)

    # ------------------------------------------------------------ screen
    def frame(self, region=None):
        """Current frame as (width, height, RGB bytes). Row-major, 3 bytes per pixel.

        region: only that part, [x, y, w, h] in 1280x720 coordinates whatever the stream's size is. It comes in the
        stream's own pixels, and much faster than the whole frame."""
        with self._lock:
            line = self.call(frame=[int(v) for v in region] if region is not None else True)
            _, w, h, n = line.split()
            data = self._r.read(int(n))
        return int(w), int(h), data

    def frame_array(self, bgr=False, region=None):
        """numpy array of shape (height, width, 3); bgr=True gives OpenCV's BGR order. Requires numpy."""
        import numpy as np
        w, h, data = self.frame(region)
        img = np.frombuffer(data, np.uint8).reshape(h, w, 3)
        return img[:, :, ::-1].copy() if bgr else img

    def cut(self, path, region):
        """Saves a part of the screen as a PNG for find(). It remembers the stream's size."""
        from PIL import Image, PngImagePlugin
        about = PngImagePlugin.PngInfo()
        about.add_text('stream', str(self.size()[1]))
        Image.fromarray(self.frame_array(region=region)).save(path, pnginfo=about)

    def find(self, picture, region=None, at_least=0.9):
        """Where `picture` is on the screen: Found(x, y, score), or None below `at_least`.

        picture: a file made with cut(), or an array from frame_array(). Brightness and contrast do not count, and
        neither do colours. region as in frame(): give one, a little larger than the picture. The whole screen
        takes a fifth of a second."""
        import numpy as np
        x0, y0, rw, rh = region if region is not None else (0, 0, 1280, 720)
        screen = _gray(self.frame_array(region=(x0, y0, rw, rh)))
        across, down = screen.shape[1] / rw, screen.shape[0] / rh
        small = _gray(_picture(picture, down * 720))
        h, w = small.shape
        if h > screen.shape[0] or w > screen.shape[1]:
            raise ValueError('the picture is larger than the region')
        scores = _alike(screen, small)
        y, x = np.unravel_index(scores.argmax(), scores.shape)
        score = float(scores[y, x])
        if score < at_least:
            return None
        return Found(round(x0 + (x + w / 2) / across), round(y0 + (y + h / 2) / down), score)

    def wait_for(self, picture, region=None, at_least=0.9, timeout=10.0, interval=0.1):
        """find() until the picture is there for two looks in a row (one may be a fade). None after `timeout`."""
        end, before = time.monotonic() + timeout, None
        while True:
            now = self.find(picture, region, at_least)
            if now and before:
                return now
            before = now
            if time.monotonic() > end:
                return None
            time.sleep(interval)

    def pixel(self, x, y):
        """(R, G, B) of one pixel. For many pixels, fetch frame() once instead."""
        w, h, data = self.frame()
        i = (y * w + x) * 3
        return data[i], data[i + 1], data[i + 2]

    def ocr(self, region=None, scale=1.0, rel=None):
        """Reads text in part of the screen (macOS Vision, Korean + English). Returns a list of lines.

        region: [x, y, w, h] in frame pixels, or rel: (x0, y0, x1, y1) as fractions of the screen.
        scale enlarges the crop before reading; 1.5-3 helps with small text.

        In Pocketbox it reads with Tesseract, in the languages macro.json names under "needs" ("text" is English,
        "text-kor" Korean). Give a region with one line of text, and look for a word you expect in what comes back.
        """
        if GUEST_PORT:
            if rel is None and region:
                w, h = self.size()
                x, y, rw, rh = region
                rel = (x / w, y / h, (x + rw) / w, (y + rh) / h)
            x0, y0, x1, y1 = rel or (0, 0, 1, 1)
            part = [round(x0 * 1280), round(y0 * 720), round((x1 - x0) * 1280), round((y1 - y0) * 720)]
            return _read(self.frame_array(region=part), scale, part[3])
        if rel is not None:
            # fractions go to psconnector-view as they are, so they hold at any picture quality
            line = self.call(ocr=[float(v) for v in rel], rel=True, scale=float(scale))
        else:
            line = self.call(ocr=list(region or []), scale=float(scale))
        return json.loads(line[2:].strip() or '[]')

    def size(self):
        """(width, height) of the stream right now (it changes when the picture quality changes)."""
        info = self.quality_info()
        if info.get('width'):
            return info['width'], info['height']
        w, h, _ = self.frame()
        return w, h

    def quality_info(self):
        """{'quality': 'low|720p|1080p', 'width', 'height', 'reconnecting'}. Empty dict on an older view."""
        try:
            return json.loads(self.call(quality='')[2:].strip() or '{}')
        except PSError:
            return {}

    def set_quality(self, quality):
        """Reconnects psconnector-view at 'low' (360p, light), '720p' or '1080p'. Takes a few seconds,
        during which there is no picture; use wait_ready() after it."""
        self.call(quality=str(quality))

    def wait_ready(self, timeout=60):
        """Waits until a quality change has finished. Returns True when connected again."""
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            note = self.quality_info().get('reconnecting')
            if not note:
                return True
            if note.startswith('reconnect failed'):
                raise PSError(note)
            time.sleep(0.5)
        return False

    def snap(self, path):
        """Saves the current frame as PNG."""
        self.call(snap=str(path))

    # ------------------------------------------------------------ other
    def osd(self, text):
        """Shows text in the top-left of the psconnector-view window (an empty string clears it)."""
        self.call(osd=str(text))

    def play(self, path, wait=True):
        """Plays a recording: a file, or a list of its events, such as a part of them. With wait=True, returns when
        playback ends. Checkpoints in it are not waited for. In Pocketbox the file is one of the macro's own, and the
        buttons ps and share are left out."""
        if not GUEST_PORT and not isinstance(path, (list, tuple, dict)):
            self.call(play=str(path))
        else:
            self._play(path)
        while wait and self.playing():
            time.sleep(0.02)

    def _play(self, recording):
        if self.playing():
            raise PSError('already playing')
        if not isinstance(recording, (list, tuple, dict)):
            with open(recording, encoding='utf-8') as f:
                recording = json.load(f)
        events = recording['events'] if isinstance(recording, dict) else recording
        events = sorted(events, key=lambda e: e.get('t', 0))
        self._halt.clear()

        def run():
            start, held = time.monotonic(), set()
            try:
                for e in events:
                    if self._halt.wait(max(0.0, start + e.get('t', 0) - time.monotonic())):
                        break
                    if e.get('b') and e['b'] not in ('ps', 'share'):
                        (held.add if e.get('a') == 'press' else held.discard)(e['b'])
                        self.call(button=e['b'], action='press' if e.get('a') == 'press' else 'release')
                    elif 's' in e:
                        self.stick(e['s'], e['x'], e['y'])
                    elif 'touch' in e:
                        self.call(touch=e['touch'], down=e.get('down', True), x=e['x'], y=e['y'])
            finally:
                for b in held:
                    self.release(b)
                self.stick('left', 0, 0)
                self.stick('right', 0, 0)
        self._player = threading.Thread(target=run, daemon=True)
        self._player.start()

    def stop(self):
        """Stops playback."""
        self._halt.set()
        if self._player:
            self._player.join()
        if not GUEST_PORT:
            self.call(stop=True)

    def playing(self):
        if self._player and self._player.is_alive():
            return True
        return not GUEST_PORT and self.call(status=True) == 'ok playing'

    @staticmethod
    def option(key, default=None):
        """What the player chose for one of the "options" of macro.json: a number, one of its choices, or True or
        False. `default` where the macro has no such option, or was not started by psconnector-view."""
        return OPTIONS.get(key, default)

    def keep(self, name):
        """Saves the screen as data/screens/NN name.png in the macro's folder, for the AI or the player to see what
        went on, such as a screen the macro does not know. 20 in a run; the next run that keeps one clears them."""
        if GUEST_PORT:
            self.call(keep=str(name))
            return
        os.makedirs('data/screens', exist_ok=True)
        if not self._kept:
            for old in os.listdir('data/screens'):
                if old.endswith('.png'):
                    os.remove(os.path.join('data/screens', old))
        self._kept += 1
        self.snap(os.path.abspath('data/screens/%02d %s.png' % (self._kept, name)))

    def store(self, name, data):
        """Keeps text or bytes in data/NAME of the macro's folder, there in the next run: a count, a log, a picture
        learned. It is written at once. 50 MB at most for all."""
        data = data.encode() if isinstance(data, str) else bytes(data)
        if not name or os.path.basename(name) != name or name.startswith('.'):
            raise ValueError('a file is kept under a plain name')
        if GUEST_PORT:
            with self._lock:
                self._sock.sendall((json.dumps({'store': name, 'bytes': len(data)}) + '\n').encode() + data)
                line = self._r.readline().decode().strip()
            if not line.startswith('ok'):
                raise PSError(line or 'no reply')
        os.makedirs('data', exist_ok=True)
        with open(os.path.join('data', name), 'wb') as f:
            f.write(data)

    def stored(self, name):
        """The bytes of store(), or None without any."""
        try:
            with open(os.path.join('data', os.path.basename(name)), 'rb') as f:
                return f.read()
        except FileNotFoundError:
            return None

    def standby(self):
        """Puts the PS5 into rest mode (this also disconnects)."""
        self.call(standby=True)

    def should_stop(self):
        """True once the run time limit set in psconnector-view is up. Check it at a safe point (end of a lap)
        and exit; you then get 2 minutes before being interrupted. False when there is no limit."""
        try:
            return self.call(should_stop=True) == 'ok yes'
        except PSError:            # older psconnector-view without time limits
            return False

    @staticmethod
    def sleep(seconds):
        time.sleep(seconds)

    @staticmethod
    def wait(cond, timeout=10.0, interval=0.1):
        """Waits until cond() is true. Returns True if that happened within timeout."""
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            if cond():
                return True
            time.sleep(interval)
        return False

    def close(self):
        if not GUEST_PORT:
            self._sock.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


# ---------------------------------------------------------------- pictures and text
def _gray(img):
    import numpy as np
    return img.astype(np.float32) @ np.float32([0.299, 0.587, 0.114]) if img.ndim == 3 else img.astype(np.float32)


_pictures = {}


def _picture(picture, height):
    """The picture as an array, as large as it is in a stream of this height."""
    import numpy as np
    if isinstance(picture, np.ndarray):
        return picture
    key = str(picture), round(height)
    if key not in _pictures:
        from PIL import Image
        with Image.open(picture) as img:
            made = float(img.info.get('stream', height))
            img = img.convert('RGB')
            if round(made) != round(height):
                size = [max(1, round(v * height / made)) for v in img.size]
                img = img.resize(size, Image.Resampling.BILINEAR)
            _pictures[key] = np.asarray(img)
    return _pictures[key]


def _alike(screen, small):
    """How alike `small` is to each place of `screen`, -1 to 1 (normalised cross-correlation)."""
    import numpy as np
    (H, W), (h, w) = screen.shape, small.shape
    small = small - small.mean()
    power = float((small * small).sum())
    if power < h * w:
        raise ValueError('the picture is all one colour: cut one with something in it')

    def fast(n):       # the next size that has only small factors
        while True:
            m = n
            for p in (2, 3, 5):
                while m % p == 0:
                    m //= p
            if m == 1:
                return n
            n += 1

    def sums(a):       # over each place the picture can be at
        s = np.zeros((H + 1, W + 1))
        s[1:, 1:] = a.cumsum(0, dtype=np.float64).cumsum(1)
        return s[h:, w:] - s[:-h, w:] - s[h:, :-w] + s[:-h, :-w]

    screen = screen - screen.mean()
    size = fast(H), fast(W)
    both = np.fft.irfft2(np.fft.rfft2(screen, size) * np.conj(np.fft.rfft2(small, size)), size)
    spread = sums(screen * screen) - sums(screen) ** 2 / (h * w)
    # a place that is all one colour is like nothing
    flat = spread < h * w
    return np.where(flat, 0, both[:H - h + 1, :W - w + 1] / np.sqrt(np.where(flat, 1, spread) * power))


_tesseract = None


def _read(img, scale, height):
    """Lines of text in an RGB array, by Tesseract's library, which stays loaded. `height`: of the part on the screen."""
    import ctypes
    import numpy as np
    from PIL import Image, ImageOps
    global _tesseract
    if _tesseract is None:
        languages = sorted(os.environ.get('PSCONNECTOR_LANGUAGES', '').split('+'), key=lambda c: c == 'eng')
        if languages == ['']:
            raise PSError('to read text, macro.json has to have "needs": ["text"], or "text-kor" and so on')
        lib = ctypes.CDLL('libtesseract.so.5')
        lib.TessBaseAPICreate.restype = ctypes.c_void_p
        lib.TessBaseAPIGetUTF8Text.restype = ctypes.c_void_p
        api = ctypes.c_void_p(lib.TessBaseAPICreate())
        # Korean asks for Chinese as well, which is not there, and says so each time
        errors, nowhere = os.dup(2), os.open(os.devnull, os.O_WRONLY)
        os.dup2(nowhere, 2)
        try:
            failed = lib.TessBaseAPIInit3(api, None, '+'.join(languages).encode())
        finally:
            os.dup2(errors, 2)
            os.close(errors)
            os.close(nowhere)
        if failed:
            raise PSError('Tesseract does not start')
        # it complains about what is left open at the end
        atexit.register(lib.TessBaseAPIDelete, api)
        # without it every syllable of Korean stands alone
        lib.TessBaseAPISetVariable(api, b'preserve_interword_spaces', b'1')
        _tesseract = lib, api
    lib, api = _tesseract
    gray = Image.fromarray(_gray(img).clip(0, 255).astype(np.uint8))
    if scale != 1:
        gray = gray.resize([max(1, round(v * scale)) for v in gray.size], Image.Resampling.BICUBIC)
    if np.asarray(gray).mean() < 128:
        gray = ImageOps.invert(gray)         # it expects dark letters on white
    gray = ImageOps.expand(ImageOps.autocontrast(gray), 20, 255)
    lib.TessBaseAPISetPageSegMode(api, 7 if height <= 48 else 6 if height < 600 else 11)   # a line, a block, anywhere
    lib.TessBaseAPISetImage(api, gray.tobytes(), gray.width, gray.height, 1, gray.width)
    lib.TessBaseAPISetSourceResolution(api, 150)
    text = ctypes.c_void_p(lib.TessBaseAPIGetUTF8Text(api))
    lines = ctypes.string_at(text).decode('utf-8', 'replace').splitlines() if text else []
    lib.TessDeleteText(text)
    return [line.strip() for line in lines if line.strip()]
