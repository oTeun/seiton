import requests
import webbrowser


def auth():
    f = open("authkey.txt", "r+")
    try:
        API_KEY = f.read()
    except Exception:
        f.close()
        f = open("authkey.txt", "a+")
        API_KEY = "error"
    if len(API_KEY) > 10:
        f.close()
        print("got key from file")
        return API_KEY

    webbrowser.open("https://anilist.co/api/v2/oauth/authorize?client_id=15298&redirect_uri=https://anilist.co/api/v2/oauth/pin&response_type=code")

    code = input("code >> ")

    options = {
        'uri': 'https://anilist.co/api/v2/oauth/token',
        'method': 'POST',
        'headers': {
            'Content-Type': 'application/json',
            'Accept': 'application/json',
        },
        'json': {
            'grant_type': 'authorization_code',
            'client_id': '15298',
            'client_secret': 'ttfaddwDtIlo5YQeQ86NeZN1OpxjvqHzBxKAB4ZI',
            'redirect_uri': 'https://anilist.co/api/v2/oauth/pin',  # http://example.com/callback
            'code': code,  # The Authorization Code received previously
        }
    }

    response = requests.post(options['uri'], headers=options['headers'], json=options['json'])
    if response.status_code == 200:
        print(response.json()['access_token'])
        API_KEY = response.json()['access_token']
        f.write(API_KEY)
        f.close()
        print("wrote key to file")
        return API_KEY
    else:
        print(response.text)
    f.close()


class API:
    def __init__(self, key):
        self.key = key