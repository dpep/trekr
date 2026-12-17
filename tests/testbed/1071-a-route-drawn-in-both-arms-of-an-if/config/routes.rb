Rails.application.routes.draw do
  if Rails.env.production?
    get "/x", to: "pages#live", as: :status
  else
    get "/x", to: "pages#debug", as: :status
  end
  unless ENV["QUIET"]
    get "/l", to: "pages#live", as: :loud
  end
  resources :pages, only: :index
  resources :pages, only: :show
end
