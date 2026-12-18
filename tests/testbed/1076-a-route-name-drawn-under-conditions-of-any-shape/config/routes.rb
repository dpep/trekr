Rails.application.routes.draw do
  get "a", to: "pages#a", as: :mod if ENV["X"]
  get "b", to: "pages#b", as: :mod unless ENV["X"]

  case ENV["Y"]
  when "1" then get "c", to: "pages#c", as: :cased
  when "2" then get "d", to: "pages#d", as: :cased
  end

  ENV["T"] ? get("h", to: "pages#h", as: :tern) : get("i", to: "pages#i", as: :tern)

  if ENV["V"]
    get "l", to: "pages#l", as: :outer
  end
  get "m", to: "pages#m", as: :outer

  if ENV["P"]
    draw :prod
  else
    draw :dev
  end

  resources :posts, only: :index if ENV["W"]
  resources :posts, only: :index

  get "n", to: "pages#n", as: :twice
  get "o", to: "pages#o", as: :twice if ENV["Q"]

  if ENV["Z"]
    get "e", to: "pages#e", as: :elsy
  elsif ENV["W"]
    get "f", to: "pages#f", as: :elsy
  else
    get "g", to: "pages#g", as: :elsy
  end
end
