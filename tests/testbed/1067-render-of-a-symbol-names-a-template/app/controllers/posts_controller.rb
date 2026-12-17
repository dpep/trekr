class PostsController < ApplicationController
  def edit; end

  def update
    render :edit
    render action: :edit
    render action: "edit", status: :ok
    redirect_to posts_path
  end
end
