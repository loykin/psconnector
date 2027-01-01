// One explicit Ask AI request. Read text nodes only, never form values, links or HTML.
(() => {
    if (document.readyState === 'loading' || !document.body) return null;
    const root = document.querySelector('article,main,[role="main"]') || document.body;
    const nodes = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let text = '';
    for (let n = 0; n < 8000 && text.length < 12000 && nodes.nextNode(); n++) {
        const node = nodes.currentNode, el = node.parentElement;
        if (!el || !node.textContent.trim() || el.isContentEditable ||
            el.closest('input,textarea,select,form,script,style,noscript,nav,aside,header,footer,button,[hidden],[aria-hidden="true"],[role="textbox"]') ||
            !el.getClientRects().length || getComputedStyle(el).visibility !== 'visible') continue;
        text += node.textContent.trim().slice(0, 12000) + '\n';
    }
    return [location.href, text.slice(0, 12000).trim()];
})()
