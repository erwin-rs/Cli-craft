const choices = document.querySelector('.choices');
const examples = [...choices.querySelectorAll('button')];
const formats = document.querySelector('.format');

const bytes = document.querySelector('#bytes');
let active;

function showExample(selected) {
  for (const button of examples) {
    const article = document.getElementById(button.getAttribute('aria-controls'));
    button.setAttribute('aria-pressed', button === selected);
    article.hidden = button !== selected;
    if (!article.hidden) active = article;
  }
  bytes.textContent = new TextEncoder().encode(active.querySelector('pre').textContent + '\n').length + ' bytes';
}

for (const button of examples) {
  button.addEventListener('click', () => showExample(button));
}
showExample(examples[0]);
choices.hidden = formats.hidden = false;

const statusMessage = document.querySelector('#status');
let timeout;
for (const button of document.querySelectorAll('.copy')) {
  button.hidden = false;
  button.addEventListener('click', async () => {
    const code = button.dataset.source
      ? document.getElementById(button.dataset.source)
      : active;
    try {
      const content = code === active
        ? [...active.querySelectorAll('.command code')].map(node => node.textContent).join(' &&\n')
        : code.textContent;
      await navigator.clipboard.writeText(content);
      statusMessage.textContent = code.id === 'setup-prompt' ? 'Prompt copied' : 'Copied to clipboard';
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
      statusMessage.textContent = 'Text selected. Use your device’s Copy command.';
    }
    clearTimeout(timeout);
    timeout = setTimeout(() => statusMessage.textContent = '', 2800);
  });
}

// Keep links to sections from the original site working.
const previousSections = {
  terminal: 'examples', simulador: 'examples', instalar: 'install',
  gates: 'workflow', rules: 'workflow', schema: 'openapi', arquitectura: 'workflow', facil: 'main', 'contenido-principal': 'main'
};
function followSection() {
  const id = location.hash.slice(1);
  const target = Object.hasOwn(previousSections, id) ? previousSections[id] : id;
  const example = examples.find(button => button.getAttribute('aria-controls') === target);
  if (example) showExample(example);
  if (example || target !== id) document.getElementById(example ? 'examples' : target).scrollIntoView();
}
window.addEventListener('hashchange', followSection);
followSection();
