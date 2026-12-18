Blog::Engine.routes.draw do
  get "posts", to: "posts#index", as: :posts
  resources Blog.resource
end
