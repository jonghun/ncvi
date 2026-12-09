(function () {
  var root = document.documentElement;
  var themeBtn = document.getElementById('themeBtn');

  try {
    var saved = localStorage.getItem('ncvi-manual-theme');
    if (saved === 'light' || saved === 'dark') {
      root.setAttribute('data-theme', saved);
    }
  } catch (_) {}

  if (themeBtn) {
    themeBtn.addEventListener('click', function () {
      var current = root.getAttribute('data-theme');
      var prefersDark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
      var next = current
        ? (current === 'dark' ? 'light' : 'dark')
        : (prefersDark ? 'light' : 'dark');
      root.setAttribute('data-theme', next);
      try {
        localStorage.setItem('ncvi-manual-theme', next);
      } catch (_) {}
    });
  }

  // Lightbox for screenshots
  var frames = document.querySelectorAll('.shot-frame');
  var lightbox = document.getElementById('lightbox');
  var lbImg = document.getElementById('lightboxImg');
  var lbCap = document.getElementById('lightboxCaption');
  var lbClose = document.getElementById('lightboxClose');

  function closeLightbox() {
    if (!lightbox) return;
    lightbox.hidden = true;
    if (lbImg) lbImg.removeAttribute('src');
  }

  if (lightbox && lbImg) {
    Array.prototype.forEach.call(frames, function (frame) {
      frame.addEventListener('click', function () {
        var img = frame.querySelector('img');
        if (!img) return;
        var figure = frame.closest('.shot');
        var caption = figure ? figure.querySelector('figcaption') : null;
        lbImg.src = img.currentSrc || img.src;
        lbImg.alt = img.alt || '';
        if (lbCap) {
          lbCap.textContent = caption ? caption.textContent.trim() : (img.alt || '');
        }
        lightbox.hidden = false;
      });
    });

    if (lbClose) {
      lbClose.addEventListener('click', closeLightbox);
    }

    lightbox.addEventListener('click', function (e) {
      if (e.target === lightbox) {
        closeLightbox();
      }
    });

    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && !lightbox.hidden) {
        closeLightbox();
      }
    });
  }
})();
