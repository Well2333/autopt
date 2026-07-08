// WebUI 访问令牌（前端侧）。令牌存 localStorage，随每个 /api 请求带上；
// 后端校验失败(401)时弹登录框。明文令牌只在本机浏览器保存，绝不写进配置响应。
const KEY = 'autopt_token';

class AuthStore {
  token = $state<string>(typeof localStorage !== 'undefined' ? localStorage.getItem(KEY) || '' : '');
  /** 是否需要用户输入令牌（无令牌或令牌失效）。 */
  needed = $state(false);

  /** 保存令牌并重载页面，使所有数据流以新令牌重建。 */
  set(t: string) {
    this.token = t.trim();
    localStorage.setItem(KEY, this.token);
    this.needed = false;
    location.reload();
  }

  /** 令牌缺失/失效：清掉并要求重新输入。 */
  require() {
    this.token = '';
    localStorage.removeItem(KEY);
    this.needed = true;
  }

  /** 用户主动换令牌/退出：清掉当前令牌并弹出登录框。 */
  logout() {
    this.require();
  }
}

export const auth = new AuthStore();
